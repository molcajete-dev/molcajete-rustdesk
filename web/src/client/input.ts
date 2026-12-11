import { cmd } from '../protocol';
import type { App } from './app';

// Mirrors RustDesk ControlKey enum values in src/proto/message.rs.
const CONTROL_KEY_BY_CODE: Record<string, number> = {
	AltLeft: 1,
	Backspace: 2,
	CapsLock: 3,
	ControlLeft: 4,
	Delete: 5,
	ArrowDown: 6,
	End: 7,
	Escape: 8,
	F1: 9,
	F10: 10,
	F11: 11,
	F12: 12,
	F2: 13,
	F3: 14,
	F4: 15,
	F5: 16,
	F6: 17,
	F7: 18,
	F8: 19,
	F9: 20,
	Home: 21,
	ArrowLeft: 22,
	MetaLeft: 23,
	PageDown: 25,
	PageUp: 26,
	Enter: 27,
	ArrowRight: 28,
	ShiftLeft: 29,
	Space: 30,
	Tab: 31,
	ArrowUp: 32,
	Pause: 46,
	PrintScreen: 57,
	Insert: 58,
	ScrollLock: 62,
	NumLock: 63,
	MetaRight: 64,
	ContextMenu: 65,
	NumpadEnter: 72,
	ShiftRight: 73,
	ControlRight: 74,
	AltRight: 75,
};

function activeMods(e: {
	ctrlKey: boolean;
	altKey: boolean;
	shiftKey: boolean;
	metaKey: boolean;
}): string {
	const mods: string[] = [];
	if (e.ctrlKey) mods.push('ctrl');
	if (e.altKey) mods.push('alt');
	if (e.shiftKey) mods.push('shift');
	if (e.metaKey) mods.push('meta');
	return mods.join('|');
}

function mouseButtonMask(button: number): number {
	switch (button) {
		case 0:
			return 0x01; // Left
		case 1:
			return 0x04; // Wheel/Middle
		case 2:
			return 0x02; // Right
		case 3:
			return 0x08; // Back
		case 4:
			return 0x10; // Forward
		default:
			return 0;
	}
}

export function setupInput(app: App) {
	const toRemote = (clientX: number, clientY: number): [number, number] => {
		const rect = app.surface.getBoundingClientRect();
		if (rect.width <= 0 || rect.height <= 0 || !app.desk.w || !app.desk.h) {
			return [0, 0];
		}
		const x = Math.round(((clientX - rect.left) / rect.width) * app.desk.w);
		const y = Math.round(((clientY - rect.top) / rect.height) * app.desk.h);
		return [
			Math.max(0, Math.min(app.desk.w, x)),
			Math.max(0, Math.min(app.desk.h, y)),
		];
	};

	app.surface.addEventListener('pointermove', (e) => {
		if (app.readOnly || !app.desk.w) return;
		const [x, y] = toRemote(e.clientX, e.clientY);
		app.send(cmd.move(x, y, activeMods(e)));
	});

	app.surface.addEventListener('pointerdown', (e) => {
		app.surface.focus();
		if (app.readOnly || !app.desk.w) return;
		const btn = mouseButtonMask(e.button);
		if (!btn) return;
		e.preventDefault();
		const [x, y] = toRemote(e.clientX, e.clientY);
		app.send(cmd.button(btn, true, x, y, activeMods(e)));
	});

	app.surface.addEventListener('pointerup', (e) => {
		if (app.readOnly || !app.desk.w) return;
		const btn = mouseButtonMask(e.button);
		if (!btn) return;
		e.preventDefault();
		const [x, y] = toRemote(e.clientX, e.clientY);
		app.send(cmd.button(btn, false, x, y, activeMods(e)));
	});

	app.surface.addEventListener('contextmenu', (e) => e.preventDefault());

	app.surface.addEventListener(
		'wheel',
		(e) => {
			if (app.readOnly || !app.desk.w) return;
			e.preventDefault();
			const dx = e.deltaX === 0 ? 0 : e.deltaX > 0 ? -1 : 1;
			const dy = e.deltaY === 0 ? 0 : e.deltaY > 0 ? -1 : 1;
			if (dx !== 0 || dy !== 0) {
				app.send(cmd.wheel(dx, dy, activeMods(e)));
			}
		},
		{ passive: false }
	);

	let composing = false;
	app.kbd.addEventListener('compositionstart', () => {
		composing = true;
	});
	app.kbd.addEventListener('compositionend', () => {
		composing = false;
		const text = app.kbd.value;
		app.kbd.value = '';
		if (text && !app.readOnly && app.desk.w) {
			app.send(cmd.keySeq(text));
		}
	});

	const sendKey = (e: KeyboardEvent, down: boolean) => {
		if (app.readOnly || !app.desk.w) return;
		if (e.isComposing || composing) return;
		if (
			document.activeElement &&
			document.activeElement !== app.surface &&
			document.activeElement !== app.kbd &&
			document.activeElement !== document.body
		) {
			return;
		}
		const mods = activeMods(e);
		const ck = CONTROL_KEY_BY_CODE[e.code];
		if (ck !== undefined) {
			e.preventDefault();
			app.send(cmd.keyCtrl(ck, down, mods));
			return;
		}
		if (e.key.length === 1) {
			const code = e.key.codePointAt(0);
			if (code !== undefined) {
				e.preventDefault();
				if (code > 127 && !e.ctrlKey && !e.altKey && !e.metaKey) {
					if (down) app.send(cmd.keySeq(e.key));
				} else {
					app.send(cmd.keyChr(code, down, mods));
				}
			}
		}
	};

	window.addEventListener('keydown', (e) => sendKey(e, true));
	window.addEventListener('keyup', (e) => sendKey(e, false));
	window.addEventListener('blur', () => {
		if (!app.readOnly && app.desk.w) {
			app.send(cmd.releaseAll);
		}
	});
}
