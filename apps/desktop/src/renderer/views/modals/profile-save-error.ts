import type { TranslateFn } from '../../../shared/i18n/index.js';

export function profileSaveError(error: unknown, t: TranslateFn): string {
  const message = error instanceof Error ? error.message : String(error);
  if (message.includes('Email is already bound to another employee')) {
    return t('profileEdit.emailConflict');
  }
  if (message.includes('Email must contain @ and no whitespace')) {
    return t('profileEdit.invalidEmail');
  }
  if (message.includes('Display name cannot be blank')) {
    return t('profileEdit.blankName');
  }
  return t('profileEdit.saveFailed');
}
