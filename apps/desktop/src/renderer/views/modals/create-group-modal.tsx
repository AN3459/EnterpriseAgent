/**
 * Modal dialog for assembling a composite multi-bot Group Chat Room (`AgentKind::Group`),
 * selecting at least 2 member bots, designating a Primary Lead (`primary_agent_id`),
 * and enrolling human Principals.
 */
import React, { useMemo, useState } from 'react';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { CardDialog, CardField, Icon } from '../../components/index.js';

export const CreateGroupModal: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();

  const candidateBots = useMemo(
    () => state.agents.filter((a) => a.kind !== 'group'),
    [state.agents],
  );

  const [name, setName] = useState('');
  const [description, setDescription] = useState('');
  const [selectedIds, setSelectedIds] = useState<string[]>(() =>
    candidateBots.slice(0, Math.min(2, candidateBots.length)).map((b) => b.id),
  );
  const [primaryId, setPrimaryId] = useState<string>(() => candidateBots[0]?.id ?? '');
  const [humanIds, setHumanIds] = useState<string[]>(() =>
    state.activePrincipalId ? [state.activePrincipalId] : [],
  );
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const toggleBot = (botId: string) => {
    setSelectedIds((prev) => {
      const next = prev.includes(botId) ? prev.filter((id) => id !== botId) : [...prev, botId];
      if (!next.includes(primaryId)) {
        setPrimaryId(next[0] ?? '');
      }
      return next;
    });
  };

  const toggleHuman = (principalId: string) => {
    setHumanIds((prev) =>
      prev.includes(principalId) ? prev.filter((id) => id !== principalId) : [...prev, principalId],
    );
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = name.trim();
    if (!trimmed) {
      setError('请输入群聊名称');
      return;
    }
    if (selectedIds.length < 2) {
      setError('群聊至少需要选择 2 位 Bot 成员（例如 Boro + 团队专家）');
      return;
    }
    setSubmitting(true);
    setError(null);
    try {
      await runtime.createGroup({
        name: trimmed,
        description: description.trim() || undefined,
        member_agent_ids: selectedIds,
        primary_agent_id: selectedIds.includes(primaryId) ? primaryId : selectedIds[0],
        human_member_ids: humanIds,
      });
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setSubmitting(false);
    }
  };

  return (
    <CardDialog
      size="md"
      title={
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: '8px' }}>
          <Icon name="users" size="md" />
          <span>新建跨 Bot 协作群聊</span>
        </span>
      }
      onClose={() => runtime.openModal(null)}
    >
      <form
        onSubmit={(e) => void handleSubmit(e)}
        style={{ display: 'flex', flexDirection: 'column', gap: '14px' }}
      >
        <CardField label="群聊名称">
          <input
            autoFocus
            placeholder="例如：代码安全应急组 / 发布审查室"
            value={name}
            onChange={(e) => setName(e.target.value)}
          />
        </CardField>

        <CardField label="群聊说明（可选）">
          <input
            placeholder="描述群聊协作目标，例如：日常开发与 OSS 漏洞修复联合值守"
            value={description}
            onChange={(e) => setDescription(e.target.value)}
          />
        </CardField>

        <div className="sand-group-picker-block">
          <div className="sand-group-picker-header">
            <span>选择群成员 Bot（至少 2 位，当前已选 {selectedIds.length}）</span>
          </div>
          <div className="sand-group-picker-list">
            {candidateBots.map((bot) => {
              const checked = selectedIds.includes(bot.id);
              const isLead = checked && primaryId === bot.id;
              return (
                <div
                  key={bot.id}
                  className="sand-group-picker-row"
                  data-selected={checked ? 'true' : 'false'}
                >
                  <label className="sand-group-picker-check">
                    <input
                      type="checkbox"
                      checked={checked}
                      onChange={() => toggleBot(bot.id)}
                    />
                    <span
                      className="sand-speaker-dot"
                      style={{ background: bot.avatar_color || '#6366f1' }}
                    >
                      {bot.name.slice(0, 1).toUpperCase()}
                    </span>
                    <span className="sand-group-picker-meta">
                      <strong>{bot.name}</strong>
                      <small>
                        @{bot.handle} · {bot.kind === 'personal' ? '私人助手' : '团队数字员工'}
                      </small>
                    </span>
                  </label>

                  {checked && (
                    <button
                      type="button"
                      className="sand-lead-toggle"
                      data-active={isLead ? 'true' : 'false'}
                      onClick={() => setPrimaryId(bot.id)}
                    >
                      {isLead ? '主控 Lead ✓' : '设为主控'}
                    </button>
                  )}
                </div>
              );
            })}
          </div>
        </div>

        {state.principals.length > 0 && (
          <div className="sand-group-picker-block">
            <div className="sand-group-picker-header">
              <span>人类成员（Principal）</span>
            </div>
            <div className="sand-group-human-chips">
              {state.principals.map((p) => {
                const active = humanIds.includes(p.id);
                return (
                  <button
                    key={p.id}
                    type="button"
                    className="sand-chip-btn"
                    data-active={active ? 'true' : 'false'}
                    onClick={() => toggleHuman(p.id)}
                  >
                    {p.display_name} ({p.role_title})
                  </button>
                );
              })}
            </div>
          </div>
        )}

        {error && <div className="sand-form-error">{error}</div>}

        <div style={{ display: 'flex', justifyContent: 'flex-end', gap: '8px', marginTop: '4px' }}>
          <button
            type="button"
            className="sand-btn"
            disabled={submitting}
            onClick={() => runtime.openModal(null)}
          >
            取消
          </button>
          <button
            type="submit"
            className="sand-btn"
            data-variant="primary"
            disabled={submitting || selectedIds.length < 2 || !name.trim()}
          >
            {submitting ? '正在创建…' : '创建协作群聊'}
          </button>
        </div>
      </form>
    </CardDialog>
  );
};
