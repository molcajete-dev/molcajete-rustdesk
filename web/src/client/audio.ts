import { cmd } from '../protocol';
import type { App } from './app';

export function createAudio(app: App) {
	let ctx: AudioContext | null = null;
	let enabled = true;
	let started = false;

	const start = async () => {
		if (started || !enabled) return;
		started = true;
		try {
			ctx = new AudioContext({ sampleRate: 48000 });
			await ctx.audioWorklet.addModule('audio.js');
			const node = new AudioWorkletNode(ctx, 'pcm-player', {
				outputChannelCount: [2],
			});
			node.connect(ctx.destination);
			const ch = new MessageChannel();
			node.port.postMessage({ port: ch.port1 }, [ch.port1]);
			app.post({ t: 'audioPort', port: ch.port2 }, [ch.port2]);
			if (ctx.state === 'suspended') {
				await ctx.resume();
			}
		} catch {
			started = false;
		}
	};

	const onGesture = () => {
		if (enabled && !started) {
			void start();
		} else if (ctx && ctx.state === 'suspended' && enabled) {
			void ctx.resume();
		}
	};

	window.addEventListener('pointerdown', onGesture, { passive: true });
	window.addEventListener('keydown', onGesture, { passive: true });

	return {
		isEnabled: () => enabled,
		setEnabled(next: boolean) {
			enabled = next;
			app.send(cmd.audio(next));
			if (next) {
				onGesture();
			} else if (ctx && ctx.state === 'running') {
				void ctx.suspend();
			}
		},
		close() {
			if (ctx) {
				void ctx.close();
				ctx = null;
			}
		},
	};
}
