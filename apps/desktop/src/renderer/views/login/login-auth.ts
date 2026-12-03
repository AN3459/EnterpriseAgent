/**
 * Pure Employee-ID Login validation, directory account presets & Boro Peek state machine
 * migrated from `Brother-拟人吉祥物设计案-·-Boro-波拉桑/src/utils/loginAuth.ts`.
 */
import type { SystemRole } from '../../../shared/ea-types.js';
import type { MascotMoodId } from '../../boro-3d/sceneConfig.js';
import { translate } from '../../../shared/i18n/index.js';
import type { Locale } from '../../../shared/i18n/index.js';
import { getActiveLocale } from '../../i18n/index.js';

export interface LoginValidationErrors {
  account?: string;
  password?: string;
}

export interface LoginValidationResult {
  valid: boolean;
  errors: LoginValidationErrors;
}

const EMAIL_PATTERN = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;

export function validateEmployeeLogin(
  account: string,
  password: string,
  locale: Locale = getActiveLocale(),
): LoginValidationResult {
  const errors: LoginValidationErrors = {};
  const trimmedAccount = account.trim();

  if (!trimmedAccount) {
    errors.account = translate(locale, 'login.errors.accountRequired');
  } else if (trimmedAccount.includes('@')) {
    if (!EMAIL_PATTERN.test(trimmedAccount)) {
      errors.account = translate(locale, 'login.errors.emailInvalid');
    }
  } else if (trimmedAccount.length < 3) {
    errors.account = translate(locale, 'login.errors.accountTooShort');
  }

  if (!password) {
    errors.password = translate(locale, 'login.errors.passwordRequired');
  } else if (password.length < 6) {
    errors.password = translate(locale, 'login.errors.passwordTooShort');
  }

  return {
    valid: !errors.account && !errors.password,
    errors,
  };
}

export interface DemoEmployeeAccount {
  employeeId: string;
  displayName: string;
  department: string;
  roleTitle: string;
  systemRole: SystemRole;
}

export const DEMO_EMPLOYEE_ACCOUNTS: ReadonlyArray<DemoEmployeeAccount> = [
  {
    employeeId: 'E1001',
    displayName: 'Alice Chen',
    department: 'SecOps & AI Platform',
    roleTitle: 'SecOps Lead · Platform Admin',
    systemRole: 'system_admin',
  },
  {
    employeeId: 'E1002',
    displayName: 'Carol Lin',
    department: 'SRE & Reliability',
    roleTitle: 'SRE Manager · Team Bot Admin',
    systemRole: 'team_bot_admin',
  },
  {
    employeeId: 'E1003',
    displayName: 'Bob Wu',
    department: 'Backend Engineering',
    roleTitle: 'Senior Backend Engineer',
    systemRole: 'member',
  },
];

export interface MicrosoftSsoAccount {
  id: string;
  employeeId: string;
  displayName: string;
  email: string;
  tenantLabel: string;
  systemRole: SystemRole;
}

export const MICROSOFT_SSO_ACCOUNTS: ReadonlyArray<MicrosoftSsoAccount> = [
  {
    id: 'ms-admin',
    employeeId: 'E1001',
    displayName: 'Alice Chen',
    email: 'alice@enterprise.local',
    tenantLabel: 'Brother Workspace · Microsoft Entra ID',
    systemRole: 'system_admin',
  },
  {
    id: 'ms-bot-admin',
    employeeId: 'E1002',
    displayName: 'Carol Lin',
    email: 'carol@enterprise.local',
    tenantLabel: 'Brother Workspace · Microsoft Entra ID',
    systemRole: 'team_bot_admin',
  },
  {
    id: 'ms-member',
    employeeId: 'E1003',
    displayName: 'Bob Wu',
    email: 'bob@enterprise.local',
    tenantLabel: 'Brother Workspace · Microsoft Entra ID',
    systemRole: 'member',
  },
];

export type LoginFocusedField = 'none' | 'account' | 'password';
export type LoginAuthPhase = 'idle' | 'submitting' | 'stamped' | 'tearing' | 'detached';
export type PrinterLedTone = 'blue' | 'amber' | 'emerald';

export interface BoroPeekState {
  mood: MascotMoodId;
  ledTone: PrinterLedTone;
  peekOffsetX: number;
  peekRotateDeg: number;
  gazeX: number;
  gazeY: number;
}

/**
 * Pure state machine driving Boro's side-peeking expression, head tilt,
 * eye gaze vector, and the top printer-slot status LED color.
 */
export function computeBoroPeekState(input: {
  focusedField: LoginFocusedField;
  showPassword: boolean;
  accountLength: number;
  authPhase: LoginAuthPhase;
  patActive: boolean;
}): BoroPeekState {
  if (input.authPhase === 'stamped') {
    return {
      mood: 'happy',
      ledTone: 'emerald',
      peekOffsetX: 4,
      peekRotateDeg: -6,
      gazeX: -0.2,
      gazeY: 0.08,
    };
  }
  if (input.authPhase === 'tearing' || input.authPhase === 'detached') {
    return {
      mood: 'happy',
      ledTone: 'emerald',
      peekOffsetX: 6,
      peekRotateDeg: -9,
      gazeX: -0.3,
      gazeY: -0.25,
    };
  }
  if (input.authPhase === 'submitting') {
    return {
      mood: 'think',
      ledTone: 'blue',
      peekOffsetX: 0,
      peekRotateDeg: -2,
      gazeX: -0.25,
      gazeY: 0.12,
    };
  }
  if (input.patActive) {
    return {
      mood: 'love',
      ledTone: 'amber',
      peekOffsetX: 4,
      peekRotateDeg: -5,
      gazeX: -0.15,
      gazeY: 0.05,
    };
  }
  if (input.focusedField === 'password' && !input.showPassword) {
    return {
      mood: 'sleep',
      ledTone: 'amber',
      peekOffsetX: 10,
      peekRotateDeg: 11,
      gazeX: 0.5,
      gazeY: -0.2,
    };
  }
  if (input.focusedField === 'password' && input.showPassword) {
    return {
      mood: 'wink',
      ledTone: 'blue',
      peekOffsetX: -2,
      peekRotateDeg: -5,
      gazeX: -0.45,
      gazeY: -0.15,
    };
  }
  if (input.focusedField === 'account') {
    const clampedLen = Math.min(Math.max(0, input.accountLength), 24);
    const gazeX = Number(Math.min(-0.08, -0.52 + clampedLen * 0.018).toFixed(3));
    return {
      mood: 'smile',
      ledTone: 'blue',
      peekOffsetX: -4,
      peekRotateDeg: -4,
      gazeX,
      gazeY: -0.18,
    };
  }
  return {
    mood: 'smile',
    ledTone: 'blue',
    peekOffsetX: 0,
    peekRotateDeg: -2,
    gazeX: -0.35,
    gazeY: -0.05,
  };
}
