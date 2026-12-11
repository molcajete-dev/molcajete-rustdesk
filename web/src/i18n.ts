export type Locale = 'en' | 'ko';

const EN = {
  connecting: 'Connecting to RustDesk peer...',
  connectionFailed: 'Connection failed',
  disconnected: 'Session disconnected',
  insecureContext: 'WebCodecs requires HTTPS or localhost.',
  missingWebCodecs: 'This browser does not support WebCodecs / OffscreenCanvas.',
  waitingApprovalTitle: 'Waiting for Approval',
  waitingApprovalDesc: 'Waiting for the remote user to accept the connection on their screen...',
  passwordTitle: 'Password Required',
  passwordDesc: 'Enter the remote password or wait for the remote user to accept.',
  passwordPlaceholder: 'Password',
  submitPassword: 'Connect',
  twoFactorTitle: 'Two-Factor Authentication',
  twoFactorDesc: 'Enter the 6-digit 2FA verification code from the remote host.',
  twoFactorPlaceholder: '6-digit code',
  submitTwoFactor: 'Verify',
  cancel: 'Disconnect',
  displays: 'Display',
  ctrlAltDel: 'Send Ctrl+Alt+Del',
  audioOn: 'Mute audio',
  audioOff: 'Unmute audio',
  files: 'Files',
  stats: 'Toggle stats',
  fullscreen: 'Toggle fullscreen',
  menu: 'Session menu',
  readOnly: 'View only',
  filesTitle: 'Remote Files',
  upload: 'Upload',
  home: 'Home',
  emptyFolder: 'Folder is empty',
  download: 'Download',
  uploadDone: 'Uploaded',
  uploadFailed: 'Failed',
  uploading: 'Uploading...',
  loadFailed: 'Failed to load folder',
  clipboardSent: 'Clipboard sent',
} as const;

const KO: Record<keyof typeof EN, string> = {
  connecting: 'RustDesk 호스트에 연결하는 중...',
  connectionFailed: '연결 실패',
  disconnected: '세션 연결 종료됨',
  insecureContext: 'WebCodecs는 HTTPS 또는 localhost 환경에서만 사용할 수 있습니다.',
  missingWebCodecs: '이 브라우저는 WebCodecs / OffscreenCanvas를 지원하지 않습니다.',
  waitingApprovalTitle: '원격 승인 대기 중',
  waitingApprovalDesc: '원격 사용자의 화면에서 연결 수락 버튼을 누를 때까지 기다리는 중입니다...',
  passwordTitle: '비밀번호 입력',
  passwordDesc: '원격 비밀번호를 입력하거나 상대방의 수락을 기다리세요.',
  passwordPlaceholder: '비밀번호',
  submitPassword: '연결',
  twoFactorTitle: '2단계 인증 (2FA)',
  twoFactorDesc: '원격 호스트의 6자리 2FA 인증 코드를 입력하세요.',
  twoFactorPlaceholder: '6자리 코드',
  submitTwoFactor: '확인',
  cancel: '연결 끊기',
  displays: '모니터 선택',
  ctrlAltDel: 'Ctrl+Alt+Del 전송',
  audioOn: '오디오 끄기',
  audioOff: '오디오 켜기',
  files: '파일 전송',
  stats: '통계 표시',
  fullscreen: '전체 화면',
  menu: '세션 메뉴',
  readOnly: '읽기 전용',
  filesTitle: '원격 파일 탐색기',
  upload: '업로드',
  home: '홈',
  emptyFolder: '폴더가 비어 있습니다',
  download: '다운로드',
  uploadDone: '업로드 완료',
  uploadFailed: '실패',
  uploading: '업로드 중...',
  loadFailed: '폴더를 불러오지 못했습니다',
  clipboardSent: '클립보드 전송됨',
};

let currentLocale: Locale =
  typeof navigator !== 'undefined' && navigator.language.toLowerCase().startsWith('ko')
    ? 'ko'
    : 'en';

export function setLocale(raw?: string) {
  if (!raw) return;
  currentLocale = raw.toLowerCase().startsWith('ko') ? 'ko' : 'en';
}

export function t(key: keyof typeof EN): string {
  return currentLocale === 'ko' ? KO[key] : EN[key];
}
