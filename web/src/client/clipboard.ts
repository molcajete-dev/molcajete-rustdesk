import { cmd } from '../protocol';
import type { App } from './app';

export function createClipboard(app: App) {
	let lastRemoteText = '';

	const pushLocalToRemote = async () => {
		if (app.readOnly || app.disablePaste || !app.desk.w) return;
		if (!navigator.clipboard?.readText) return;
		try {
			const text = await navigator.clipboard.readText();
			if (text && text !== lastRemoteText) {
				lastRemoteText = text;
				app.send(cmd.clipboard(text));
			}
		} catch {
			// Clipboard read denied by browser permissions policy or missing focus.
		}
	};

	window.addEventListener('focus', () => {
		void pushLocalToRemote();
	});
	app.surface.addEventListener('pointerdown', () => {
		void pushLocalToRemote();
	});

	return {
		onRemoteText(text: string) {
			if (app.disableCopy) return;
			lastRemoteText = text;
			if (navigator.clipboard?.writeText) {
				void navigator.clipboard.writeText(text).catch(() => {});
			}
		},
	};
}
