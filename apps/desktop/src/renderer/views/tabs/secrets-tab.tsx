import React, { useState } from 'react';
import type { AgentProfile } from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { canManageAgentProfile } from '../../bot-config-navigation/index.js';
import {
  CardField,
  CardItem,
  CardItems,
  Icon,
  IconButton,
  PasswordField,
} from '../../components/index.js';
import { useI18n } from '../../i18n/index.js';

export const SecretsTab: React.FC<{ agent: AgentProfile }> = ({ agent }) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const { t } = useI18n();
  const canManage = canManageAgentProfile(agent, state.activePrincipalId);

  const [name, setName] = useState('');
  const [targetHost, setTargetHost] = useState('api.github.com');
  const [headerName, setHeaderName] = useState('Authorization');
  const [description, setDescription] = useState('');
  const [value, setValue] = useState('');

  const handleSave = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!canManage || !name.trim() || !targetHost.trim() || !headerName.trim() || !value.trim()) {
      return;
    }
    try {
      await runtime.putSecret({
        agentId: agent.id,
        name: name.trim(),
        description: description.trim() || undefined,
        target_host: targetHost.trim(),
        header_name: headerName.trim(),
        value,
      });
      setName('');
      setDescription('');
      setValue('');
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: '16px' }}>
      <p style={{ margin: 0, fontSize: '12px', color: 'var(--sand-text-secondary)' }}>
        {t('tabs.secrets.intro')}
      </p>

      <CardItems title={t('tabs.secrets.title')}>
        {state.secrets.length === 0 ? (
          <CardItem
            title={t('tabs.secrets.emptyTitle')}
            description={t('tabs.secrets.emptyDesc', { handle: agent.handle })}
          />
        ) : (
          state.secrets.map((sec) => (
            <CardItem
              key={sec.id}
              leading={<Icon name="key" size="sm" />}
              title={sec.name}
              description={`${sec.header_name} -> ${sec.target_host} · ${sec.redacted_preview}`}
              trailing={
                canManage ? (
                  <IconButton
                    icon="trash"
                    label={t('tabs.secrets.revoke', { name: sec.name })}
                    size="sm"
                    onClick={() => void runtime.deleteSecret(agent.id, sec.name)}
                  />
                ) : undefined
              }
            />
          ))
        )}
      </CardItems>

      {canManage ? (
        <form
          onSubmit={(e) => void handleSave(e)}
          style={{ display: 'flex', flexDirection: 'column', gap: '10px' }}
        >
          <div className="sand-row-2">
            <CardField label={t('tabs.secrets.name')}>
              <input
                placeholder={t('tabs.secrets.namePlaceholder')}
                value={name}
                onChange={(e) => setName(e.target.value)}
              />
            </CardField>
            <CardField label={t('tabs.secrets.targetHost')}>
              <input
                placeholder="api.github.com"
                value={targetHost}
                onChange={(e) => setTargetHost(e.target.value)}
              />
            </CardField>
          </div>
          <div className="sand-row-2">
            <CardField label={t('tabs.secrets.header')}>
              <input
                placeholder="Authorization"
                value={headerName}
                onChange={(e) => setHeaderName(e.target.value)}
              />
            </CardField>
            <PasswordField
              label={t('tabs.secrets.value')}
              placeholder={t('tabs.secrets.valuePlaceholder')}
              value={value}
              onChange={setValue}
            />
          </div>
          <CardField label={t('tabs.secrets.purpose')}>
            <input
              placeholder={t('tabs.secrets.purposePlaceholder')}
              value={description}
              onChange={(e) => setDescription(e.target.value)}
            />
          </CardField>
          <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
            <button type="submit" className="sand-btn" data-variant="primary" data-size="sm">
              {t('tabs.secrets.store')}
            </button>
          </div>
        </form>
      ) : (
        <div className="sand-readonly-note">{t('tabs.secrets.readonly')}</div>
      )}
    </div>
  );
};
