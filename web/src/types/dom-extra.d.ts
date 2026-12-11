interface MediaStreamTrackGenerator extends MediaStreamTrack {
	readonly writable: WritableStream<VideoFrame>;
}
declare var MediaStreamTrackGenerator: {
	prototype: MediaStreamTrackGenerator;
	new (init: { kind: 'video' | 'audio' }): MediaStreamTrackGenerator;
};

interface Keyboard {
	lock(keyCodes?: string[]): Promise<void>;
	unlock(): void;
}
interface Navigator {
	readonly keyboard?: Keyboard;
}

interface Window {
	fps: number;
	rustdeskStats: unknown;
}
