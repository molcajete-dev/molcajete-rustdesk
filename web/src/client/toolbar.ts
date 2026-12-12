import { emitOpenMenu } from '../bridge';
import { t } from '../i18n';
import { cmd, type DisplayEntry } from '../protocol';
import { el, type App } from './app';

export function setupToolbar(
	app: App,
	opts: {
		onToggleAudio: () => boolean;
		onToggleFiles: () => void;
		onToggleStats: () => void;
	}
) {
	const roBadge = el('ro-badge');
	const displaySelect = el<HTMLSelectElement>('display-select');
	const cadBtn = el<HTMLButtonElement>('cad-btn');
	const audioBtn = el<HTMLButtonElement>('audio-btn');
	const filesBtn = el<HTMLButtonElement>('files-btn');
	const statsBtn = el<HTMLButtonElement>('stats-btn');
	const fsBtn = el<HTMLButtonElement>('fs-btn');
	const menuBtn = el<HTMLButtonElement>('menu-btn');

	let audioActive = true;
	const applyLocale = () => {
		roBadge.textContent = t('readOnly');
		cadBtn.title = t('ctrlAltDel');
		audioBtn.textContent = audioActive ? t('audioOn') : t('audioOff');
		filesBtn.textContent = t('files');
		statsBtn.textContent = t('stats');
		fsBtn.textContent = t('fullscreen');
		menuBtn.textContent = t('menu');
	};
	applyLocale();

	if (app.inIframe) {
		menuBtn.hidden = false;
	}

	let hideTimer: ReturnType<typeof setTimeout> | undefined;
	const showTools = () => {
		app.tools.classList.add('show');
		clearTimeout(hideTimer);
		hideTimer = setTimeout(() => {
			if (!app.tools.matches(':hover')) {
				app.tools.classList.remove('show');
			}
		}, 2500);
	};
	window.addEventListener('pointermove', showTools, { passive: true });
	app.tools.addEventListener('pointerenter', () => clearTimeout(hideTimer));

	displaySelect.addEventListener('change', () => {
		app.send(cmd.display(Number(displaySelect.value)));
	});
	cadBtn.addEventListener('click', () => app.send(cmd.ctrlAltDel));
	audioBtn.addEventListener('click', () => {
		audioActive = opts.onToggleAudio();
		audioBtn.textContent = audioActive ? t('audioOn') : t('audioOff');
		audioBtn.classList.toggle('on', audioActive);
	});
	filesBtn.addEventListener('click', opts.onToggleFiles);
	statsBtn.addEventListener('click', opts.onToggleStats);
	fsBtn.addEventListener('click', () => {
		if (!document.fullscreenElement) {
			void document.documentElement.requestFullscreen().catch(() => {});
		} else {
			void document.exitFullscreen().catch(() => {});
		}
	});
	menuBtn.addEventListener('click', () => emitOpenMenu());

	return {
		applyLocale,
		updateHello(opts2: {
			readOnly: boolean;
			audio: boolean;
			canFiles: boolean;
			displays?: { selected: number; available: DisplayEntry[] };
		}) {
			roBadge.hidden = !opts2.readOnly;
			cadBtn.hidden = opts2.readOnly;
			audioBtn.hidden = !opts2.audio;
			audioBtn.classList.toggle('on', opts2.audio && audioActive);
			filesBtn.hidden = !opts2.canFiles;

			if (opts2.displays && opts2.displays.available.length > 1) {
				displaySelect.replaceChildren();
				for (const d of opts2.displays.available) {
					const opt = document.createElement('option');
					opt.value = String(d.id);
					opt.textContent = `${d.name} (${d.width}×${d.height})`;
					opt.selected = d.id === opts2.displays.selected;
					displaySelect.appendChild(opt);
				}
				displaySelect.hidden = false;
			} else {
				displaySelect.hidden = true;
			}
			app.tools.classList.add('show');
		},
		setSelectedDisplay(id: number) {
			displaySelect.value = String(id);
		},
	};
}
