import React, { useEffect, useRef, useState } from 'react';
import type { OfficeTemplate } from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { bytesToBase64 } from '../../chat-composer-draft-flow/attachments.js';
import { CardItem, CardItems, Icon, IconButton } from '../../components/index.js';
import { useI18n } from '../../i18n/index.js';

const MAX_TEMPLATE_BYTES = 30 * 1024 * 1024;

export function OfficeTemplatesPanel() {
  const runtime = useAppRuntime();
  const state = useAppState();
  const { t } = useI18n();
  const picker = useRef<HTMLInputElement>(null);
  const [templates, setTemplates] = useState<OfficeTemplate[]>([]);
  const [agentId, setAgentId] = useState('');
  const [pending, setPending] = useState(false);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<
    'office.loadError' | 'office.uploadError' | 'office.deleteError' | 'office.fileError' | null
  >(null);
  const agentName = (id: string) => state.agents.find((agent) => agent.id === id)?.name ?? id;

  useEffect(() => {
    let stale = false;
    const load = async () => {
      try {
        const items = await runtime.listOfficeTemplates();
        if (!stale) setTemplates(items);
      } catch {
        if (!stale) setError('office.loadError');
      } finally {
        if (!stale) setLoading(false);
      }
    };
    void load();
    return () => {
      stale = true;
    };
  }, [runtime]);

  async function upload(file: File) {
    if (!/\.pptx$/i.test(file.name) || file.size > MAX_TEMPLATE_BYTES || file.size === 0) {
      setError('office.fileError');
      return;
    }
    setPending(true);
    setError(null);
    try {
      const item = await runtime.uploadOfficeTemplate({
        name: file.name.slice(0, -5).trim().slice(0, 120),
        description: '',
        agent_id: agentId || undefined,
        data_base64: bytesToBase64(new Uint8Array(await file.arrayBuffer())),
      });
      setTemplates((current) => [...current, item]);
    } catch {
      setError('office.uploadError');
    } finally {
      setPending(false);
    }
  }

  async function remove(template: OfficeTemplate) {
    if (!window.confirm(t('office.confirmDelete', { name: template.name }))) return;
    setError(null);
    setPending(true);
    try {
      await runtime.deleteOfficeTemplate(template.id);
      setTemplates((current) => current.filter(({ id }) => id !== template.id));
    } catch {
      setError('office.deleteError');
    } finally {
      setPending(false);
    }
  }

  return (
    <>
      <div className="sand-office-templates">
        <CardItems title={t('office.templates')}>
          {loading && (
            <div className="sand-info-empty" role="status">
              {t('office.loadingTemplates')}
            </div>
          )}
          {templates.map((template) => (
            <CardItem
              key={template.id}
              title={template.name}
              description={[
                template.builtin
                  ? t('office.builtin')
                  : template.agent_id
                    ? agentName(template.agent_id)
                    : t('office.global'),
                t('office.layoutCount', { count: template.layouts.length }),
                template.description,
              ]
                .filter(Boolean)
                .join(' · ')}
              leading={<Icon name="file-text" size="md" />}
              trailing={
                !template.builtin ? (
                  <IconButton
                    icon="trash"
                    size="sm"
                    label={t('office.deleteTemplate', { name: template.name })}
                    disabled={pending}
                    onClick={() => {
                      void remove(template);
                    }}
                  />
                ) : undefined
              }
            />
          ))}
        </CardItems>
      </div>
      <div className="sand-office-template-actions">
        <div className="sand-field-control sand-office-template-scope">
          <select
            aria-label={t('office.templateScope')}
            disabled={pending}
            value={agentId}
            onChange={(event) => setAgentId(event.currentTarget.value)}
          >
            <option value="">{t('office.global')}</option>
            {state.agents
              .filter((agent) => agent.kind === 'team_bot')
              .map((agent) => (
                <option value={agent.id} key={agent.id}>
                  {agent.name}
                </option>
              ))}
          </select>
        </div>
        <button
          className="sand-btn"
          data-variant="secondary"
          type="button"
          disabled={loading || pending}
          onClick={() => picker.current?.click()}
        >
          <Icon name="plus" size="sm" />
          {t('office.uploadTemplate')}
        </button>
        <input
          type="file"
          accept=".pptx"
          hidden
          ref={picker}
          onChange={(event) => {
            const file = event.currentTarget.files?.[0];
            event.currentTarget.value = '';
            if (file) void upload(file);
          }}
        />
      </div>
      {error && (
        <div className="sand-error-strip" role="alert">
          {t(error)}
        </div>
      )}
    </>
  );
}
