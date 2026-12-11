export const Bin = {
	Video: 0x01,
	Audio: 0x02,
	Cursor: 0x03,
} as const;

export const CodecId = {
	VP9: 1,
	H264: 2,
	H265: 3,
	VP8: 4,
	AV1: 5,
} as const;

export interface DisplayEntry {
	id: number;
	name: string;
	width: number;
	height: number;
}

export interface FilesConfig {
	upload: boolean;
	download: boolean;
}

export interface MolcajeteHelloConfig {
	disableCopy?: boolean;
	disablePaste?: boolean;
	presentMode?: 'auto' | 'canvas';
}

export interface HelloMessage {
	t: 'hello';
	w: number;
	h: number;
	os?: string;
	hostname?: string;
	audio: boolean;
	readOnly?: boolean;
	files?: FilesConfig;
	displays?: { selected: number; available: DisplayEntry[] };
	molcajete?: MolcajeteHelloConfig;
}

export interface AuthRequiredMessage {
	t: 'auth_required';
	mode: 'click_only' | 'password_or_click' | 'password' | '2fa';
	canPassword: boolean;
	waitingApproval: boolean;
	error?: string | null;
}

export interface PermissionsMessage {
	t: 'permissions';
	readOnly: boolean;
	audio: boolean;
	disableCopy: boolean;
	disablePaste: boolean;
	files: FilesConfig;
}

export interface MolcajeteStatsMessage {
	t: 'molcajete_stats';
	rttMs?: number;
	bytesToBrowser: number;
	bytesToHost: number;
}

export type ServerMessage =
	| HelloMessage
	| AuthRequiredMessage
	| PermissionsMessage
	| MolcajeteStatsMessage
	| { t: 'audio_format'; sampleRate: number; channels: number }
	| { t: 'display_changed'; display: number; w: number; h: number; cursorEmbedded: boolean }
	| { t: 'cursor_id'; id: string }
	| { t: 'cursor_pos'; x: number; y: number }
	| { t: 'clip'; d: string };

export const cmd = {
	auth: (password: string) => `auth,${password}`,
	tfa: (code: string) => `tfa,${code}`,
	move: (x: number, y: number, mods = '') =>
		mods ? `m,${x},${y},${mods}` : `m,${x},${y}`,
	button: (btnMask: number, down: boolean, x: number, y: number, mods = '') =>
		mods
			? `b,${btnMask},${down ? 1 : 0},${x},${y},${mods}`
			: `b,${btnMask},${down ? 1 : 0},${x},${y}`,
	wheel: (dx: number, dy: number, mods = '') =>
		mods ? `w,${dx},${dy},${mods}` : `w,${dx},${dy}`,
	keyCtrl: (ck: number, down: boolean, mods = '') =>
		mods ? `kc,${ck},${down ? 1 : 0},${mods}` : `kc,${ck},${down ? 1 : 0}`,
	keyChr: (chr: number, down: boolean, mods = '') =>
		mods ? `kch,${chr},${down ? 1 : 0},${mods}` : `kch,${chr},${down ? 1 : 0}`,
	keySeq: (seq: string) => `ks,${seq}`,
	releaseAll: 'kr',
	ctrlAltDel: 'cad',
	clipboard: (text: string) => `c,${text}`,
	audio: (on: boolean) => `au,${on ? 1 : 0}`,
	display: (id: number) => `ds,${id}`,
	keyframe: 'kf',
	pong: (sent: number) => `po,${sent}`,
} as const;

export interface VideoHeader {
	codecId: number;
	key: boolean;
	display: number;
	seq: number;
	pts: number;
}

export const VIDEO_HEADER_BYTES = 16;

export function parseVideoHeader(b: Uint8Array): VideoHeader {
	const dv = new DataView(b.buffer, b.byteOffset, VIDEO_HEADER_BYTES);
	return {
		codecId: b[1],
		key: (b[2] & 1) === 1,
		display: b[3],
		seq: dv.getUint32(4, false),
		pts: Number(dv.getBigInt64(8, false)),
	};
}

export interface Stats {
	t: 'stats';
	fps: number;
	kbps: number;
	codec: string | null;
	dropped: number;
}

export type FromWorker =
	| { t: 'frame'; frame: VideoFrame }
	| { t: 'status'; s: 'open' | 'closed' }
	| { t: 'fatal'; code: number; reason: string }
	| { t: 'unsupported' }
	| { t: 'cursor'; buf: ArrayBuffer }
	| { t: 'log'; s: string }
	| Stats
	| ServerMessage;

export type ToWorker =
	| {
			t: 'init';
			canvas: OffscreenCanvas;
			url: string;
			presentToMain: boolean;
	  }
	| { t: 'send'; d: string }
	| { t: 'audioPort'; port: MessagePort }
	| { t: 'close' };

export interface PcmChunk {
	l: Float32Array;
	r: Float32Array;
}
