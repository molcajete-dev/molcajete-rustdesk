import { emitLeave } from '../bridge';
import { t } from '../i18n';
import { cmd, type AuthRequiredMessage } from '../protocol';
import { el, type App } from './app';

export function createAuthModal(app: App) {
	const overlay = el('auth-overlay');
	const spinner = el('auth-spinner');
	const title = el('auth-title');
	const desc = el('auth-desc');
	const errEl = el('auth-err');
	const form = el('auth-form');
	const input = el<HTMLInputElement>('auth-input');
	const submit = el<HTMLButtonElement>('auth-submit');
	const cancelForm = el<HTMLButtonElement>('auth-cancel-form');
	const waitActions = el('auth-wait-actions');
	const cancelWait = el<HTMLButtonElement>('auth-cancel-wait');

	let currentMode: AuthRequiredMessage['mode'] = 'click_only';

	const disconnect = () => {
		app.post({ t: 'close' });
		emitLeave();
	};
	cancelForm.addEventListener('click', disconnect);
	cancelWait.addEventListener('click', disconnect);

	const handleSubmit = () => {
		const value = input.value;
		if (!value.trim()) return;
		errEl.hidden = true;
		if (currentMode === '2fa') {
			app.send(cmd.tfa(value.trim()));
		} else {
			app.send(cmd.auth(value));
		}
		input.value = '';
	};
	submit.addEventListener('click', handleSubmit);
	input.addEventListener('keydown', (e) => {
		if (e.key === 'Enter') {
			e.preventDefault();
			handleSubmit();
		}
	});

	return {
		show(msg: AuthRequiredMessage) {
			currentMode = msg.mode;
			spinner.hidden = !msg.waitingApproval;
			cancelForm.textContent = t('cancel');
			cancelWait.textContent = t('cancel');

			if (msg.error) {
				errEl.textContent = msg.error;
				errEl.hidden = false;
			} else {
				errEl.hidden = true;
			}

			if (msg.mode === '2fa') {
				title.textContent = t('twoFactorTitle');
				desc.textContent = t('twoFactorDesc');
				input.type = 'text';
				input.inputMode = 'numeric';
				input.placeholder = t('twoFactorPlaceholder');
				submit.textContent = t('submitTwoFactor');
				form.hidden = false;
				waitActions.hidden = true;
			} else if (msg.canPassword) {
				title.textContent = t('passwordTitle');
				desc.textContent = t('passwordDesc');
				input.type = 'password';
				input.inputMode = 'text';
				input.placeholder = t('passwordPlaceholder');
				submit.textContent = t('submitPassword');
				form.hidden = false;
				waitActions.hidden = true;
			} else {
				title.textContent = t('waitingApprovalTitle');
				desc.textContent = t('waitingApprovalDesc');
				form.hidden = true;
				waitActions.hidden = false;
			}

			overlay.classList.add('open');
			if (!form.hidden) {
				setTimeout(() => input.focus(), 50);
			}
		},
		hide() {
			overlay.classList.remove('open');
			errEl.hidden = true;
			input.value = '';
		},
	};
}
