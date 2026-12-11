import type { ToWorker } from '../protocol';

export interface App {
	worker: Worker;
	post: (m: ToWorker, transfer?: Transferable[]) => void;
	send: (d: string) => void;
	surface: HTMLElement;
	kbd: HTMLTextAreaElement;
	tools: HTMLElement;
	readOnly: boolean;
	disableCopy: boolean;
	disablePaste: boolean;
	inIframe: boolean;
	desk: { w: number; h: number };
	session: string | null;
}

export function el<T extends HTMLElement = HTMLElement>(id: string): T {
	const node = document.getElementById(id);
	if (!node) throw new Error(`Missing element #${id}`);
	return node as T;
}
