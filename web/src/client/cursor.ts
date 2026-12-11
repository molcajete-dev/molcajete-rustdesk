import type { App } from './app';

export function createCursor(app: App) {
	const cache = new Map<string, string>();
	let activeCss = '';

	const applyCss = (css: string) => {
		if (css === activeCss) return;
		activeCss = css;
		app.surface.style.cursor = css;
	};

	return {
		onData(buf: ArrayBuffer) {
			if (buf.byteLength < 17) return;
			const dv = new DataView(buf);
			const id = dv.getBigUint64(1, false).toString();
			const hotx = dv.getInt16(9, false);
			const hoty = dv.getInt16(11, false);
			const width = dv.getUint16(13, false);
			const height = dv.getUint16(15, false);
			const rgba = new Uint8ClampedArray(buf, 17);
			if (rgba.byteLength !== width * height * 4) return;

			const canvas = document.createElement('canvas');
			canvas.width = width;
			canvas.height = height;
			const ctx = canvas.getContext('2d');
			if (!ctx) return;
			ctx.putImageData(new ImageData(rgba, width, height), 0, 0);
			const css = `url("${canvas.toDataURL('image/png')}") ${hotx} ${hoty}, auto`;
			cache.set(id, css);
			applyCss(css);
		},
		onId(id: string) {
			const cached = cache.get(id);
			if (cached) applyCss(cached);
		},
	};
}
