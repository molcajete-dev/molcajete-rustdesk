import { Bin, CodecId, cmd, parseVideoHeader, VIDEO_HEADER_BYTES } from './protocol';
import type { FromWorker, PcmChunk, ServerMessage, ToWorker } from './protocol';

declare const self: DedicatedWorkerGlobalScope;

let ws: WebSocket | null = null;
let url = '';
let presentToMain = false;
let canvas: OffscreenCanvas | null = null;
let ctx: OffscreenCanvasRenderingContext2D | null = null;
let videoDecoder: VideoDecoder | null = null;
let activeCodecId = 0;
let activeCodecString: string | null = null;
let waitingKey = true;
let tsCounter = 0;

let audioDecoder: AudioDecoder | null = null;
let audioPort: MessagePort | null = null;
let audioTs = 0;
let audioSampleRate = 48000;
let audioChannels = 2;

let stopped = false;
let kfRequestedAt = 0;

const stats = {
	frames: 0,
	bytes: 0,
	dropped: 0,
	lastReport: performance.now(),
};

function post(m: FromWorker, transfer: Transferable[] = []) {
	self.postMessage(m, transfer);
}

function send(s: string) {
	if (ws && ws.readyState === WebSocket.OPEN) {
		ws.send(s);
	}
}

function get2dContext(c: OffscreenCanvas): OffscreenCanvasRenderingContext2D | null {
	if (ctx) return ctx;
	try {
		return c.getContext('2d', { alpha: false, desynchronized: true });
	} catch {
		try {
			return c.getContext('2d');
		} catch {
			return null;
		}
	}
}

function resetVideoDecoder() {
	if (videoDecoder && videoDecoder.state !== 'closed') {
		try {
			videoDecoder.close();
		} catch {}
	}
	videoDecoder = null;
	activeCodecId = 0;
	activeCodecString = null;
	waitingKey = true;
}

function requestKeyframe() {
	const now = performance.now();
	if (now - kfRequestedAt > 500) {
		kfRequestedAt = now;
		send(cmd.keyframe);
	}
}

const hex2 = (x: number) => x.toString(16).padStart(2, '0');

function codecFromH264Sps(d: Uint8Array): string | null {
	for (let i = 0; i + 6 < d.length; i++) {
		if (
			d[i] === 0 &&
			d[i + 1] === 0 &&
			((d[i + 2] === 1 && (d[i + 3] & 0x1f) === 7) ||
				(d[i + 2] === 0 && d[i + 3] === 1 && (d[i + 4] & 0x1f) === 7))
		) {
			const off = d[i + 2] === 1 ? i + 4 : i + 5;
			if (off + 2 < d.length) {
				return 'avc1.' + hex2(d[off]) + hex2(d[off + 1]) + hex2(d[off + 2]);
			}
		}
	}
	return null;
}

function resolveCodecString(codecId: number, payload: Uint8Array): string {
	switch (codecId) {
		case CodecId.VP9:
			return 'vp09.00.10.08';
		case CodecId.H264:
			return codecFromH264Sps(payload) ?? 'avc1.64002a';
		case CodecId.H265:
			return 'hev1.1.6.L120.90';
		case CodecId.VP8:
			return 'vp8';
		case CodecId.AV1:
			return 'av01.0.08M.08';
		default:
			return 'vp09.00.10.08';
	}
}

function ensureVideoDecoder(codecId: number, payload: Uint8Array): boolean {
	const codecStr = resolveCodecString(codecId, payload);
	if (
		videoDecoder &&
		videoDecoder.state !== 'closed' &&
		activeCodecId === codecId &&
		activeCodecString === codecStr
	) {
		return true;
	}
	resetVideoDecoder();
	try {
		const dec = new VideoDecoder({
			output: (frame) => {
				stats.frames++;
				if (presentToMain) {
					post({ t: 'frame', frame }, [frame]);
				} else if (canvas) {
					if (
						canvas.width !== frame.displayWidth ||
						canvas.height !== frame.displayHeight
					) {
						canvas.width = frame.displayWidth;
						canvas.height = frame.displayHeight;
					}
					ctx = get2dContext(canvas);
					ctx?.drawImage(frame, 0, 0);
					frame.close();
				} else {
					frame.close();
				}
			},
			error: (e) => {
				post({ t: 'log', s: `VideoDecoder error: ${e.message}` });
				resetVideoDecoder();
				requestKeyframe();
			},
		});
		dec.configure({
			codec: codecStr,
			optimizeForLatency: true,
			hardwareAcceleration: 'no-preference',
		});
		videoDecoder = dec;
		activeCodecId = codecId;
		activeCodecString = codecStr;
		waitingKey = false;
		return true;
	} catch (e) {
		post({ t: 'log', s: `VideoDecoder configure(${codecStr}) failed: ${e}` });
		return false;
	}
}

function onVideo(b: Uint8Array) {
	if (b.byteLength <= VIDEO_HEADER_BYTES) return;
	const hdr = parseVideoHeader(b);
	const payload = b.subarray(VIDEO_HEADER_BYTES);
	stats.bytes += b.byteLength;

	if (waitingKey && !hdr.key && hdr.codecId !== activeCodecId) {
		stats.dropped++;
		requestKeyframe();
		return;
	}
	if (hdr.key || !videoDecoder || activeCodecId !== hdr.codecId) {
		if (!hdr.key && !videoDecoder) {
			stats.dropped++;
			requestKeyframe();
			return;
		}
		if (hdr.key) {
			if (!ensureVideoDecoder(hdr.codecId, payload)) {
				stats.dropped++;
				return;
			}
		}
	}
	if (!videoDecoder || videoDecoder.state === 'closed') {
		stats.dropped++;
		return;
	}
	// Backpressure safety: keep decode queue shallow for interactive latency.
	if (videoDecoder.decodeQueueSize > 8 && !hdr.key) {
		stats.dropped++;
		return;
	}
	tsCounter += 16_667;
	try {
		videoDecoder.decode(
			new EncodedVideoChunk({
				type: hdr.key ? 'key' : 'delta',
				timestamp: tsCounter,
				data: payload,
			})
		);
	} catch (e) {
		post({ t: 'log', s: `VideoDecoder decode failed: ${e}` });
		resetVideoDecoder();
		requestKeyframe();
	}
}

function ensureAudioDecoder() {
	if (audioDecoder && audioDecoder.state !== 'closed') return;
	if (typeof AudioDecoder === 'undefined') return;
	try {
		audioDecoder = new AudioDecoder({
			output: (data) => {
				if (!audioPort) {
					data.close();
					return;
				}
				const n = data.numberOfFrames;
				const l = new Float32Array(n);
				const r = new Float32Array(n);
				try {
					data.copyTo(l, { planeIndex: 0, format: 'f32-planar' });
					if (data.numberOfChannels > 1) {
						data.copyTo(r, { planeIndex: 1, format: 'f32-planar' });
					} else {
						r.set(l);
					}
					const chunk: PcmChunk = { l, r };
					audioPort.postMessage(chunk, [l.buffer, r.buffer]);
				} finally {
					data.close();
				}
			},
			error: (e) => {
				post({ t: 'log', s: `AudioDecoder error: ${e.message}` });
			},
		});
		audioDecoder.configure({
			codec: 'opus',
			sampleRate: audioSampleRate,
			numberOfChannels: audioChannels,
		});
	} catch (e) {
		post({ t: 'log', s: `AudioDecoder configure failed: ${e}` });
	}
}

function onAudio(b: Uint8Array) {
	if (b.byteLength <= 1 || !audioPort) return;
	ensureAudioDecoder();
	if (!audioDecoder || audioDecoder.state !== 'closed') {
		audioTs += 20_000;
		try {
			audioDecoder?.decode(
				new EncodedAudioChunk({
					type: 'key',
					timestamp: audioTs,
					data: b.subarray(1),
				})
			);
		} catch {}
	}
}

function onText(s: string) {
	let m: ServerMessage;
	try {
		m = JSON.parse(s) as ServerMessage;
	} catch {
		return;
	}
	if (m.t === 'hello' && canvas) {
		if (canvas.width !== m.w || canvas.height !== m.h) {
			canvas.width = m.w;
			canvas.height = m.h;
		}
		ctx = get2dContext(canvas);
		resetVideoDecoder();
	} else if (m.t === 'display_changed') {
		if (canvas && (canvas.width !== m.w || canvas.height !== m.h)) {
			canvas.width = m.w;
			canvas.height = m.h;
		}
		resetVideoDecoder();
	} else if (m.t === 'audio_format') {
		audioSampleRate = m.sampleRate || 48000;
		audioChannels = m.channels || 2;
		if (audioDecoder && audioDecoder.state !== 'closed') {
			try {
				audioDecoder.close();
			} catch {}
			audioDecoder = null;
		}
	}
	post(m);
}

function connect() {
	if (stopped) return;
	const sock = new WebSocket(url);
	ws = sock;
	sock.binaryType = 'arraybuffer';
	sock.addEventListener('open', () => {
		if (stopped) {
			try {
				sock.close(1000, 'Client disconnected');
			} catch {}
			return;
		}
		post({ t: 'status', s: 'open' });
	});
	sock.addEventListener('close', (ev) => {
		resetVideoDecoder();
		if (stopped || ev.code === 1000) {
			post({ t: 'status', s: 'closed' });
			return;
		}
		stopped = true;
		post({ t: 'fatal', code: ev.code, reason: ev.reason || '' });
	});
	sock.addEventListener('message', (e: MessageEvent<string | ArrayBuffer>) => {
		if (typeof e.data === 'string') {
			onText(e.data);
			return;
		}
		const b = new Uint8Array(e.data);
		switch (b[0]) {
			case Bin.Video:
				onVideo(b);
				break;
			case Bin.Audio:
				onAudio(b);
				break;
			case Bin.Cursor:
				post({ t: 'cursor', buf: e.data }, [e.data]);
				break;
		}
	});
}

setInterval(() => {
	const now = performance.now();
	const dt = (now - stats.lastReport) / 1000;
	if (dt <= 0) return;
	const fps = Math.round(stats.frames / dt);
	const kbps = Math.round((stats.bytes * 8) / (dt * 1000));
	stats.frames = 0;
	stats.bytes = 0;
	stats.lastReport = now;
	post({
		t: 'stats',
		fps,
		kbps,
		codec: activeCodecString,
		dropped: stats.dropped,
	});
}, 1000);

self.addEventListener('message', (e: MessageEvent<ToWorker>) => {
	const m = e.data;
	switch (m.t) {
		case 'init':
			canvas = m.canvas;
			url = m.url;
			presentToMain = m.presentToMain;
			ctx = get2dContext(canvas);
			if (typeof VideoDecoder === 'undefined') {
				post({ t: 'unsupported' });
				return;
			}
			connect();
			break;
		case 'send':
			send(m.d);
			break;
		case 'audioPort':
			audioPort = m.port;
			break;
		case 'close':
			stopped = true;
			resetVideoDecoder();
			try {
				ws?.close(1000, 'Client closed');
			} catch {}
			break;
	}
});
