import React from 'react';
import type { GroupMemberActivity } from '../../shared/ea-types.js';
import { useI18n } from '../i18n/index.js';

export function GroupActivity({ members }: { members: GroupMemberActivity[] }) {
  const { t } = useI18n();
  return (
    <div className="sand-group-activity-bar" aria-live="polite">
      <span className="sand-ephemeral-dot" />
      <div className="sand-group-activity-list">
        {members.map((act) => (
          <span key={act.agent_id} className="sand-group-activity-chip" data-role={act.role}>
            @{act.handle} ·{' '}
            {act.role
              ? t(act.role === 'primary' ? 'details.primaryActor' : 'details.advisoryReadonly')
              : act.detail || act.status}
          </span>
        ))}
      </div>
    </div>
  );
}
