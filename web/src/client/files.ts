import { t } from '../i18n';
import type { FilesConfig } from '../protocol';
import { el, type App } from './app';

interface FileEntry {
	name: string;
	dir: boolean;
	size: number;
	mtime: number;
}

interface Listing {
	path: string;
	entries: FileEntry[];
}

function formatSize(n: number): string {
	if (n < 1024) return `${n} B`;
	if (n < 1 << 20) return `${(n / 1024).toFixed(1)} KB`;
	if (n < 1 << 30) return `${(n / 1048576).toFixed(1)} MB`;
	return `${(n / 1073741824).toFixed(2)} GB`;
}

export function createFiles(app: App) {
	const drawer = el('files');
	const titleEl = el('files-title');
	const uploadBtn = el<HTMLButtonElement>('files-upload-btn');
	const fileInput = el<HTMLInputElement>('files-input');
	const closeBtn = el<HTMLButtonElement>('files-close');
	const crumbsEl = el('files-crumbs');
	const listEl = el('files-list');

	let currentPath = '';
	let cfg: FilesConfig = { upload: false, download: false };

	const apiUrl = (op: string, q: Record<string, string>) => {
		const params = new URLSearchParams(app.session ? { ...q, session: app.session } : q);
		return `../files/${op}?${params.toString()}`;
	};

	const renderCrumbs = (path: string) => {
		crumbsEl.replaceChildren();
		const homeLink = document.createElement('a');
		homeLink.textContent = t('home');
		homeLink.addEventListener('click', () => void load(''));
		crumbsEl.appendChild(homeLink);

		const sep = path.includes('\\') && !path.includes('/') ? '\\' : '/';
		const parts = path.split(/[\\/]/).filter(Boolean);
		let acc = path.startsWith('/') ? '/' : '';
		for (const part of parts) {
			const slash = document.createElement('span');
			slash.textContent = '/';
			crumbsEl.appendChild(slash);

			acc = acc === '' || acc === '/' ? `${acc}${part}` : `${acc}${sep}${part}`;
			const target = acc;
			const link = document.createElement('a');
			link.textContent = part;
			link.addEventListener('click', () => void load(target));
			crumbsEl.appendChild(link);
		}
	};

	const applyLocale = () => {
		titleEl.textContent = t('filesTitle');
		uploadBtn.textContent = t('upload');
		renderCrumbs(currentPath);
	};
	applyLocale();

	const load = async (path: string) => {
		currentPath = path;
		renderCrumbs(path);
		listEl.replaceChildren();
		try {
			const resp = await fetch(apiUrl('list', { path }));
			if (!resp.ok) {
				throw new Error(await resp.text());
			}
			const data = (await resp.json()) as Listing;
			currentPath = data.path;
			renderCrumbs(data.path);
			if (!data.entries.length) {
				const empty = document.createElement('div');
				empty.className = 'f-empty';
				empty.textContent = t('emptyFolder');
				listEl.appendChild(empty);
				return;
			}
			const sep = data.path.includes('\\') && !data.path.includes('/') ? '\\' : '/';
			for (const entry of data.entries) {
				const row = document.createElement('div');
				row.className = 'f-row';
				const nameEl = document.createElement('span');
				nameEl.className = 'f-name';
				nameEl.textContent = entry.dir ? `📁 ${entry.name}` : `📄 ${entry.name}`;
				const metaEl = document.createElement('span');
				metaEl.className = 'f-meta';
				metaEl.textContent = entry.dir ? '' : formatSize(entry.size);
				row.append(nameEl, metaEl);

				const fullPath =
					data.path === ''
						? entry.name
						: data.path.endsWith(sep)
							? `${data.path}${entry.name}`
							: `${data.path}${sep}${entry.name}`;

				row.addEventListener('click', () => {
					if (entry.dir) {
						void load(fullPath);
					} else if (cfg.download) {
						const a = document.createElement('a');
						a.href = apiUrl('download', { path: fullPath });
						a.download = entry.name;
						document.body.appendChild(a);
						a.click();
						a.remove();
					}
				});
				listEl.appendChild(row);
			}
		} catch {
			const err = document.createElement('div');
			err.className = 'f-empty';
			err.textContent = t('loadFailed');
			listEl.appendChild(err);
		}
	};

	uploadBtn.addEventListener('click', () => fileInput.click());
	fileInput.addEventListener('change', async () => {
		const files = Array.from(fileInput.files ?? []);
		fileInput.value = '';
		for (const f of files) {
			try {
				await fetch(apiUrl('upload', { path: currentPath, name: f.name }), {
					method: 'PUT',
					body: f,
				});
			} catch {}
		}
		await load(currentPath);
	});

	closeBtn.addEventListener('click', () => drawer.classList.remove('open'));

	return {
		applyLocale,
		updateConfig(next: FilesConfig) {
			cfg = next;
			uploadBtn.hidden = !cfg.upload;
		},
		toggle() {
			const open = drawer.classList.toggle('open');
			if (open) void load(currentPath);
		},
		close() {
			drawer.classList.remove('open');
		},
	};
}
