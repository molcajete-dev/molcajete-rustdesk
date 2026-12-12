import { emitReady, emitStats, emitStatus, listenHostMessages } from '../bridge';
import { setLocale, t } from '../i18n';
import type { FromWorker, ToWorker } from '../protocol';
import { el, type App } from './app';
import { createAudio } from './audio';
import { createAuthModal } from './auth';
import { createClipboard } from './clipboard';
import { createCursor } from './cursor';
import { createFiles } from './files';
import { setupInput } from './input';
import { setupToolbar } from './toolbar';

// Boot the worker via a data: URL so it keeps secure-context APIs (WebCodecs)
// inside molcajete-gateway's opaque-origin sandboxed iframe.
function startWorker(): Worker {
	const script = new URL('worker.js', location.href).href;
	const loader = `importScripts(${JSON.stringify(script)});`;
	return new Worker(`data:text/javascript,${encodeURIComponent(loader)}`);
}

function main() {
	const canvas = el<HTMLCanvasElement>('screen');
	const videoEl = el<HTMLVideoElement>('video-present');
	const statusEl = el('status');
	const statsEl = el('stats');
	const params = new URLSearchParams(location.search);
	window.fps = 0;
	window.rustdeskStats = {};

	if (!window.isSecureContext) {
		statusEl.textContent = t('insecureContext');
		emitStatus('failed', t('connectionFailed'), t('insecureContext'));
		return;
	}
	if (!('VideoDecoder' in window) || !canvas.transferControlToOffscreen) {
		statusEl.textContent = t('missingWebCodecs');
		emitStatus('failed', t('connectionFailed'), t('missingWebCodecs'));
		return;
	}

	const session = params.get('session');
	const wsUrl = new URL('../ws', location.href);
	wsUrl.protocol = location.protocol === 'https:' ? 'wss:' : 'ws:';
	if (session) wsUrl.searchParams.set('session', session);

	const worker = startWorker();
	let workerSpoke = false;
	worker.addEventListener('message', () => (workerSpoke = true), { once: true });
	worker.addEventListener('error', (e) => {
		if (workerSpoke) return;
		const detail = e.message || t('connectionFailed');
		statusEl.style.display = '';
		statusEl.textContent = detail;
		emitStatus('failed', t('connectionFailed'), detail);
	});

	const post = (m: ToWorker, transfer: Transferable[] = []) =>
		worker.postMessage(m, transfer);

	const app: App = {
		worker,
		post,
		send: (d) => post({ t: 'send', d }),
		surface: el('surface'),
		kbd: el<HTMLTextAreaElement>('kbd'),
		tools: el('tools'),
		readOnly: false,
		disableCopy: false,
		disablePaste: false,
		inIframe: window !== window.top,
		desk: { w: 0, h: 0 },
		session,
	};

	const authModal = createAuthModal(app);
	const cursor = createCursor(app);
	const audio = createAudio(app);
	const clipboard = createClipboard(app);
	const files = createFiles(app);
	let showStats = false;

	const toolbar = setupToolbar(app, {
		onToggleAudio: () => {
			const next = !audio.isEnabled();
			audio.setEnabled(next);
			return next;
		},
		onToggleFiles: () => files.toggle(),
		onToggleStats: () => {
			showStats = !showStats;
			statsEl.style.display = showStats ? 'block' : 'none';
		},
	});

	setupInput(app);

	const fitSurface = () => {
		if (!app.desk.w || !app.desk.h) return;
		const vw = window.innerWidth;
		const vh = window.innerHeight;
		const scale = Math.min(vw / app.desk.w, vh / app.desk.h);
		app.surface.style.width = `${Math.floor(app.desk.w * scale)}px`;
		app.surface.style.height = `${Math.floor(app.desk.h * scale)}px`;
	};
	window.addEventListener('resize', fitSurface);

	const useVideoPresenter =
		params.get('present') !== 'canvas' &&
		typeof MediaStreamTrackGenerator !== 'undefined';

	let videoWriter: WritableStreamDefaultWriter<VideoFrame> | null = null;
	if (useVideoPresenter) {
		try {
			const gen = new MediaStreamTrackGenerator({ kind: 'video' });
			videoEl.srcObject = new MediaStream([gen]);
			videoWriter = gen.writable.getWriter();
			videoEl.hidden = false;
			canvas.hidden = true;
		} catch {
			videoWriter = null;
		}
	}

	const offscreen = canvas.transferControlToOffscreen();
	post(
		{
			t: 'init',
			canvas: offscreen,
			url: wsUrl.href,
			presentToMain: videoWriter !== null,
		},
		[offscreen]
	);

	statusEl.textContent = t('connecting');
	emitStatus('connecting', t('connecting'));

	let ready = false;
	worker.addEventListener('message', (ev: MessageEvent<FromWorker>) => {
		const m = ev.data;
		switch (m.t) {
			case 'frame':
				if (videoWriter) {
					void videoWriter.write(m.frame).catch(() => m.frame.close());
				} else {
					m.frame.close();
				}
				break;
			case 'auth_required':
				// Reveal iframe so user can enter password/2FA or watch click-approval wait.
				statusEl.style.display = 'none';
				emitStatus('connected');
				authModal.show(m);
				break;
			case 'hello':
				ready = true;
				authModal.hide();
				statusEl.style.display = 'none';
				app.desk = { w: m.w, h: m.h };
				app.readOnly = Boolean(m.readOnly);
				app.disableCopy = Boolean(m.molcajete?.disableCopy);
				app.disablePaste = Boolean(m.molcajete?.disablePaste);
				fitSurface();
				files.updateConfig(m.files ?? { upload: false, download: false });
				toolbar.updateHello({
					readOnly: app.readOnly,
					audio: m.audio,
					canFiles: Boolean(m.files?.upload || m.files?.download),
					displays: m.displays,
				});
				emitStatus('connected');
				break;
			case 'display_changed':
				app.desk = { w: m.w, h: m.h };
				fitSurface();
				toolbar.setSelectedDisplay(m.display);
				break;
			case 'permissions':
				app.readOnly = m.readOnly;
				app.disableCopy = m.disableCopy;
				app.disablePaste = m.disablePaste;
				files.updateConfig(m.files);
				toolbar.updateHello({
					readOnly: m.readOnly,
					audio: m.audio,
					canFiles: m.files.upload || m.files.download,
				});
				break;
			case 'cursor':
				cursor.onData(m.buf);
				break;
			case 'cursor_id':
				cursor.onId(m.id);
				break;
			case 'clip':
				clipboard.onRemoteText(m.d);
				break;
			case 'stats':
				window.fps = m.fps;
				window.rustdeskStats = m;
				if (showStats) {
					statsEl.textContent = `${m.codec ?? '-'} | ${m.fps} fps | ${m.kbps} kbps | drop ${m.dropped}`;
				}
				break;
			case 'molcajete_stats':
				emitStats({
					rttMs: m.rttMs,
					bytesToBrowser: m.bytesToBrowser,
					bytesToHost: m.bytesToHost,
				});
				break;
			case 'unsupported':
				statusEl.style.display = '';
				statusEl.textContent = t('missingWebCodecs');
				emitStatus('failed', t('connectionFailed'), t('missingWebCodecs'));
				break;
			case 'fatal':
				authModal.hide();
				statusEl.style.display = '';
				statusEl.textContent = m.reason || t('connectionFailed');
				emitStatus('failed', t('connectionFailed'), m.reason || undefined);
				break;
			case 'status':
				if (m.s === 'closed' && ready) {
					statusEl.style.display = '';
					statusEl.textContent = t('disconnected');
					emitStatus('disconnected', t('disconnected'));
				}
				break;
		}
	});

	listenHostMessages({
		onInit: (msg) => {
			if (msg.theme === 'light' || msg.theme === 'dark') {
				document.documentElement.setAttribute('data-theme', msg.theme);
			}
			if (msg.locale) {
				setLocale(msg.locale);
				toolbar.applyLocale();
				files.applyLocale();
				if (!ready && statusEl.style.display !== 'none') {
					statusEl.textContent = t('connecting');
				}
			}
		},
		onDisconnect: () => {
			post({ t: 'close' });
			audio.close();
		},
	});
	emitReady();
}

main();
