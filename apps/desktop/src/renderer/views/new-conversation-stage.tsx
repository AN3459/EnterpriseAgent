/**
 * Inline New Conversation & Group Creation Stage (`sand-new-chat-stage`),
 * modeled faithfully on `grok-bot-client-source/src/renderer/chat-new-conversation/group.ts`.
 * Lets the user pick 1 Bot (opens/continues 1:1 chat) or 2+ Bots (auto-creates Group Chat + sends first turn)
 * using the `To:` recipient token bar + unified bottom composer with attachment upload!
 */
import React, { useEffect, useId, useMemo, useRef, useState } from 'react';
import type {
  AgentProfile,
  BotTemplateRecipe,
  BotVisibility,
  PickedAttachmentPayload,
  ServerWorkspaceEntry,
  StagedAttachment,
} from '../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../app-runtime/index.js';
import { canConfigureSystem } from '../bot-config-navigation/index.js';
import {
  admitPickedAttachments,
  buildDefaultGroupName,
  readBrowserFilesAsPayloads,
} from '../chat-composer-draft-flow/attachments.js';
import {
  AgentAvatar,
  CardField,
  ChatComposer,
  GroupAvatar,
  Icon,
  IconButton,
  RepoPeerActivityBanner,
} from '../components/index.js';
import { useI18n } from '../i18n/index.js';

function isLoopbackDaemonUrl(raw: string | null | undefined): boolean {
  if (!raw) return true;
  try {
    const host = new URL(raw).hostname.replace(/^\[|\]$/g, '').toLowerCase();
    return host === '127.0.0.1' || host === 'localhost' || host === '::1';
  } catch {
    return true;
  }
}

export const NewConversationStage: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const { t } = useI18n();
  const recipientInputId = useId();

  const selectableBots = useMemo(
    () => state.agents.filter((a) => a.kind !== 'group'),
    [state.agents],
  );

  const [recipientIds, setRecipientIds] = useState<string[]>([]);
  const [recipientHumanIds, setRecipientHumanIds] = useState<string[]>([]);
  const [visibility, setVisibility] = useState<BotVisibility>('organization');
  const [query, setQuery] = useState('');
  const [groupName, setGroupName] = useState('');
  const [primaryId, setPrimaryId] = useState<string | null>(null);
  const [draft, setDraft] = useState('');
  const [stagedAttachments, setStagedAttachments] = useState<StagedAttachment[]>([]);
  const [attachmentNotice, setAttachmentNotice] = useState<string | null>(null);
  const [dragOver, setDragOver] = useState(false);
  const [busy, setBusy] = useState(false);
  const [serverWorkspaces, setServerWorkspaces] = useState<ServerWorkspaceEntry[]>([]);
  const [workspacePath, setWorkspacePath] = useState('');
  const [customWorkspacePath, setCustomWorkspacePath] = useState('');
  const [workspaceLoading, setWorkspaceLoading] = useState(true);
  const [templates, setTemplates] = useState<BotTemplateRecipe[]>([]);
  const [templateBusy, setTemplateBusy] = useState(false);

  const dragDepthRef = useRef(0);
  const isSysAdmin = canConfigureSystem(state.authSession?.principal ?? null);
  const isLocalDaemon = isLoopbackDaemonUrl(state.endpointSettings?.daemonUrl);

  useEffect(() => {
    let cancelled = false;
    setWorkspaceLoading(true);
    void runtime
      .listServerWorkspaces()
      .then((list) => {
        if (cancelled) return;
        setServerWorkspaces(list);
      })
      .catch(() => {
        if (!cancelled) setServerWorkspaces([]);
      })
      .finally(() => {
        if (!cancelled) setWorkspaceLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [runtime, t]);

  useEffect(() => {
    void runtime
      .listBotTemplates()
      .then(setTemplates)
      .catch(() => setTemplates([]));
  }, [runtime]);

  useEffect(() => {
    void runtime.mainRpc
      .listEnterprisePrincipals()
      .then((principals) => {
        if (principals.length > 0) {
          runtime.appStore.update((prev) => ({ ...prev, principals }));
        }
      })
      .catch(() => {});
  }, [runtime]);

  const groupModeSeeded = useRef(false);
  useEffect(() => {
    if (groupModeSeeded.current || !state.composingGroupMode || recipientIds.length > 0) return;
    const boro = state.agents.find((a) => a.kind === 'personal');
    if (boro) {
      groupModeSeeded.current = true;
      setRecipientIds([boro.id]);
    }
  }, [state.composingGroupMode, state.agents, recipientIds.length]);

  useEffect(() => {
    if (workspacePath) {
      void runtime.refreshRepoActiveClaims(workspacePath);
    }
  }, [runtime, workspacePath]);

  const workspaceOptions = useMemo<ServerWorkspaceEntry[]>(() => {
    const managed: ServerWorkspaceEntry = {
      path: '',
      name: t('workspace.managedName'),
      kind: 'managed_sandbox',
      is_git_repo: false,
    };
    const base = serverWorkspaces.length > 0 ? serverWorkspaces : [managed];
    if (workspacePath && !base.some((entry) => entry.path === workspacePath)) {
      return [
        ...base,
        {
          path: workspacePath,
          name: workspacePath,
          kind: 'directory',
          is_git_repo: false,
        },
      ];
    }
    return base;
  }, [serverWorkspaces, workspacePath, t]);

  const selectedBots = useMemo(
    () =>
      recipientIds
        .map((id) => selectableBots.find((a) => a.id === id))
        .filter((a): a is AgentProfile => Boolean(a)),
    [recipientIds, selectableBots],
  );

  const currentPrincipalId = state.authSession?.principal.id ?? state.activePrincipalId;
  const selectableHumans = useMemo(
    () => state.principals.filter((p) => p.id !== currentPrincipalId),
    [state.principals, currentPrincipalId],
  );
  const selectedHumans = useMemo(
    () =>
      recipientHumanIds
        .map((id) => state.principals.find((p) => p.id === id))
        .filter((p): p is NonNullable<typeof p> => Boolean(p)),
    [recipientHumanIds, state.principals],
  );
  const isCreatingGroup =
    Boolean(state.composingGroupMode) || selectedBots.length >= 2 || selectedHumans.length >= 1;
  const canLaunch = selectedBots.length > 0 || selectedHumans.length > 0;
  const resolvedPrimaryId =
    primaryId && recipientIds.includes(primaryId) ? primaryId : (recipientIds[0] ?? null);
  const autoBoro =
    selectedHumans.length > 0 && selectedBots.length === 0
      ? (state.agents.find((a) => a.kind === 'personal') ?? null)
      : null;
  const groupBots = autoBoro ? [autoBoro] : selectedBots;
  const leadBotId = resolvedPrimaryId ?? autoBoro?.id;
  const headerBot = groupBots[0];
  const title = isCreatingGroup
    ? groupName.trim() || t('sidebar.newGroupTitle')
    : t('newChat.title');
  const subtitle = isCreatingGroup
    ? t('newChat.subtitleGroup', { count: groupBots.length + selectedHumans.length })
    : headerBot
      ? t('newChat.subtitleDm', { name: headerBot.name })
      : t('newChat.subtitleEmpty');

  const filteredHumans = useMemo(() => {
    const q = query.trim().toLowerCase();
    return selectableHumans.filter(
      (p) =>
        !recipientHumanIds.includes(p.id) &&
        (!q ||
          p.display_name.toLowerCase().includes(q) ||
          (p.employee_id ?? '').toLowerCase().includes(q) ||
          (p.department ?? '').toLowerCase().includes(q) ||
          p.role_title.toLowerCase().includes(q) ||
          p.email.toLowerCase().includes(q)),
    );
  }, [selectableHumans, recipientHumanIds, query]);

  const filteredCandidates = useMemo(() => {
    const q = query.trim().toLowerCase();
    return selectableBots.filter(
      (b) =>
        !recipientIds.includes(b.id) &&
        (!q ||
          b.name.toLowerCase().includes(q) ||
          b.handle.toLowerCase().includes(q) ||
          b.description.toLowerCase().includes(q)),
    );
  }, [selectableBots, recipientIds, query]);

  const admitPayloads = (payloads: PickedAttachmentPayload[]) => {
    const { next, notice } = admitPickedAttachments(stagedAttachments, payloads);
    setStagedAttachments(next);
    if (notice) {
      setAttachmentNotice(notice);
      window.setTimeout(() => setAttachmentNotice(null), 4500);
    }
  };

  const handlePickFiles = async () => {
    try {
      const picked = await runtime.mainRpc.pickAttachmentFiles();
      if (picked.length > 0) admitPayloads(picked);
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    }
  };

  const handleBrowserFiles = async (files: File[]) => {
    try {
      const payloads = await readBrowserFilesAsPayloads(
        files,
        (f) => window.grokDesktop?.getPathForFile(f) ?? '',
        (p) => runtime.mainRpc.readLocalFileForAttachment({ filePath: p }),
      );
      admitPayloads(payloads);
    } catch (err) {
      setAttachmentNotice(err instanceof Error ? err.message : String(err));
      window.setTimeout(() => setAttachmentNotice(null), 4500);
    }
  };

  const handleBrowseLocalWorkspace = async () => {
    try {
      const picked = await runtime.mainRpc.pickWorkspaceDirectory();
      if (picked) {
        setWorkspacePath(picked);
        setCustomWorkspacePath(picked);
      }
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    }
  };

  const handleApplyCustomWorkspace = () => {
    const trimmed = customWorkspacePath.trim();
    if (trimmed) setWorkspacePath(trimmed);
  };

  const handleLaunch = async () => {
    if (!canLaunch || busy) return;
    const boro = state.agents.find((a) => a.kind === 'personal') ?? null;
    const agentIds =
      recipientIds.length === 0 && selectedHumans.length > 0 && boro ? [boro.id] : recipientIds;
    setBusy(true);
    try {
      await runtime.launchConversationFromComposer({
        recipientAgentIds: agentIds,
        recipientHumanIds,
        groupName: isCreatingGroup ? groupName : undefined,
        primaryAgentId: isCreatingGroup ? (resolvedPrimaryId ?? agentIds[0]) : undefined,
        visibility: isCreatingGroup ? visibility : undefined,
        prompt: draft.trim() || t('newChat.kickstartPrompt'),
        stagedAttachments,
        workspaceCwd: workspacePath,
      });
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const activeModelLabel = state.daemonConfig?.provider.model ?? t('chat.configureModel');

  return (
    <main
      className="sand-chat-main sand-new-chat-stage"
      data-drag-over={dragOver ? 'true' : 'false'}
      onDragEnter={(e) => {
        if (!e.dataTransfer?.types?.includes('Files')) return;
        e.preventDefault();
        dragDepthRef.current += 1;
        setDragOver(true);
      }}
      onDragOver={(e) => {
        if (!e.dataTransfer?.types?.includes('Files')) return;
        e.preventDefault();
        e.dataTransfer.dropEffect = 'copy';
      }}
      onDragLeave={(e) => {
        if (!e.dataTransfer?.types?.includes('Files')) return;
        dragDepthRef.current = Math.max(0, dragDepthRef.current - 1);
        if (dragDepthRef.current === 0) setDragOver(false);
      }}
      onDrop={(e) => {
        if (!e.dataTransfer?.types?.includes('Files')) return;
        e.preventDefault();
        dragDepthRef.current = 0;
        setDragOver(false);
        const files = Array.from(e.dataTransfer?.files ?? []);
        if (files.length > 0) void handleBrowserFiles(files);
      }}
    >
      {dragOver && (
        <div className="sand-chat-drop-overlay" aria-hidden="true">
          <div className="sand-chat-drop-overlay__badge">{t('newChat.dropOverlay')}</div>
        </div>
      )}

      <header className="sand-chat-header">
        <div className="sand-new-chat-header-identity">
          {selectedBots.length > 1 ? (
            <GroupAvatar members={selectedBots} theme={state.theme} size="sm" />
          ) : headerBot ? (
            headerBot.kind === 'personal' ? (
              <AgentAvatar size="sm" name={headerBot.name} theme={state.theme} mood="smile" />
            ) : (
              <span
                className="sand-speaker-dot"
                style={{ background: headerBot.avatar_color || '#6366f1' }}
              >
                {headerBot.name.slice(0, 1).toUpperCase()}
              </span>
            )
          ) : (
            <span className="sand-group-header-icon">
              <Icon name={isCreatingGroup ? 'users' : 'pencil-square'} size="sm" />
            </span>
          )}
          <div className="sand-new-chat-header-text">
            <h1 className="sand-title-name" title={title}>
              {title}
            </h1>
            <span className="sand-title-sub" title={subtitle}>
              {subtitle}
            </span>
          </div>
        </div>

        <div className="sand-toolbar-actions">
          {isCreatingGroup && (
            <button
              type="button"
              className="sand-btn"
              data-size="sm"
              data-variant="primary"
              data-testid="new-chat-create-group"
              disabled={!canLaunch || busy}
              onClick={() => void handleLaunch()}
            >
              {t('newChat.createGroup')}
            </button>
          )}
          <IconButton
            icon="close"
            label={t('newChat.cancel')}
            onClick={() => runtime.cancelNewConversation()}
          />
        </div>
      </header>

      <div className="sand-new-chat-body">
        <div className="sand-new-chat-content">
          <CardField label={t('newChat.sendTo')} htmlFor={recipientInputId}>
            <div className="sand-new-chat-to-tokens">
              {selectedBots.map((bot) => (
                <span key={bot.id} className="sand-recipient-pill">
                  <span
                    className="sand-recipient-pill__dot"
                    style={{
                      background:
                        bot.kind === 'personal' ? '#1884fc' : bot.avatar_color || '#6366f1',
                    }}
                  />
                  <span className="sand-recipient-pill__label" title={bot.name}>
                    {bot.name}
                  </span>
                  <button
                    type="button"
                    aria-label={t('newChat.remove', { name: bot.name })}
                    onClick={() => setRecipientIds((prev) => prev.filter((id) => id !== bot.id))}
                  >
                    <Icon name="close" size="xs" />
                  </button>
                </span>
              ))}
              {selectedHumans.map((person) => (
                <span key={person.id} className="sand-recipient-pill" data-kind="human">
                  <span className="sand-recipient-pill__dot" style={{ background: '#d97706' }} />
                  <span className="sand-recipient-pill__label" title={person.display_name}>
                    {person.display_name}
                  </span>
                  <button
                    type="button"
                    aria-label={t('newChat.remove', { name: person.display_name })}
                    onClick={() =>
                      setRecipientHumanIds((prev) => prev.filter((id) => id !== person.id))
                    }
                  >
                    <Icon name="close" size="xs" />
                  </button>
                </span>
              ))}
              {autoBoro && (
                <span className="sand-recipient-pill" data-kind="auto-boro">
                  <span className="sand-recipient-pill__dot" style={{ background: '#1884fc' }} />
                  <span className="sand-recipient-pill__label">
                    @{autoBoro.handle} · {t('newChat.autoBoroHint')}
                  </span>
                </span>
              )}
              <input
                id={recipientInputId}
                type="text"
                className="sand-new-chat-to-input"
                placeholder={
                  selectedBots.length === 0 ? t('newChat.searchEmpty') : t('newChat.searchMore')
                }
                value={query}
                onChange={(e) => setQuery(e.target.value)}
              />
            </div>
          </CardField>
          <div className="sand-new-chat-workspace">
            <div className="sand-field-with-action" data-remote={!isLocalDaemon}>
              <CardField label={t('workspace.label')}>
                <select
                  aria-label={t('workspace.selectAria')}
                  value={workspacePath}
                  disabled={workspaceLoading}
                  onChange={(e) => setWorkspacePath(e.target.value)}
                >
                  {workspaceOptions.map((workspace) => (
                    <option key={workspace.path || 'managed'} value={workspace.path}>
                      {workspace.kind === 'managed_sandbox'
                        ? t('workspace.managedName')
                        : workspace.name}
                    </option>
                  ))}
                </select>
              </CardField>
              {isLocalDaemon ? (
                <button
                  type="button"
                  className="sand-btn"
                  onClick={() => void handleBrowseLocalWorkspace()}
                >
                  {t('workspace.browseLocal')}
                </button>
              ) : (
                <div className="sand-field-with-action">
                  <div className="sand-field-control">
                    <input
                      aria-label={t('workspace.customPath')}
                      placeholder={t('workspace.customPlaceholder')}
                      value={customWorkspacePath}
                      onChange={(e) => setCustomWorkspacePath(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter' && !e.nativeEvent.isComposing) {
                          e.preventDefault();
                          handleApplyCustomWorkspace();
                        }
                      }}
                    />
                  </div>
                  <button
                    type="button"
                    className="sand-btn"
                    disabled={!customWorkspacePath.trim()}
                    onClick={handleApplyCustomWorkspace}
                  >
                    {t('workspace.usePath')}
                  </button>
                </div>
              )}
            </div>
            <p className="sand-new-chat-workspace-hint">
              {workspaceLoading
                ? t('workspace.loading')
                : isLocalDaemon
                  ? t('workspace.localHint')
                  : t('workspace.remoteHint')}
            </p>
          </div>

          {state.activeRepoPeers.length > 0 && (
            <RepoPeerActivityBanner
              peers={state.activeRepoPeers}
              onSwitchSession={(sid) => void runtime.selectSession(sid)}
            />
          )}

          {isCreatingGroup && (
            <div className="sand-new-group-settings">
              <div className="sand-new-group-fields">
                <CardField label={t('groupModal.name')}>
                  <input
                    placeholder={t('newChat.groupNamePlaceholder', {
                      name: buildDefaultGroupName(groupBots.map((bot) => bot.name)),
                    })}
                    value={groupName}
                    onChange={(e) => setGroupName(e.target.value)}
                  />
                </CardField>
                <CardField label={t('newChat.visibility')}>
                  <select
                    value={visibility}
                    onChange={(e) => setVisibility(e.target.value as BotVisibility)}
                  >
                    <option value="organization">{t('newChat.visibilityOrganization')}</option>
                    <option value="restricted">{t('newChat.visibilityRestricted')}</option>
                  </select>
                </CardField>
              </div>
              {groupBots.length > 0 && (
                <div
                  className="sand-new-group-lead-strip"
                  role="group"
                  aria-label={t('newChat.lead')}
                >
                  <span className="sand-field-label">{t('newChat.lead')}</span>
                  {groupBots.map((bot) => (
                    <button
                      key={bot.id}
                      type="button"
                      className="sand-lead-choice-pill"
                      aria-pressed={leadBotId === bot.id}
                      onClick={() => setPrimaryId(bot.id)}
                    >
                      @{bot.handle}
                    </button>
                  ))}
                </div>
              )}
            </div>
          )}

          {templates.length > 0 && (
            <details className="sand-new-chat-templates">
              <summary>
                <span>{t('newChat.templates')}</span>
                <Icon name="chevron-down" size="sm" />
              </summary>
              <div className="sand-new-chat-roster">
                {templates.map((template) => (
                  <button
                    key={template.id}
                    type="button"
                    className="sand-new-chat-candidate"
                    disabled={templateBusy}
                    onClick={() => {
                      setTemplateBusy(true);
                      void runtime
                        .createBotFromTemplate({
                          templateId: template.id,
                          initiator: 'template_import',
                        })
                        .then((agent) => {
                          setRecipientIds((prev) =>
                            prev.includes(agent.id) ? prev : [...prev, agent.id],
                          );
                          setQuery('');
                        })
                        .catch((err) =>
                          runtime.setError(err instanceof Error ? err.message : String(err)),
                        )
                        .finally(() => setTemplateBusy(false));
                    }}
                  >
                    <span
                      className="sand-speaker-dot"
                      style={{ background: template.role === 'secops' ? '#8b5cf6' : '#10b981' }}
                    >
                      {template.name.slice(0, 1)}
                    </span>
                    <div className="sand-new-chat-candidate__meta">
                      <div className="sand-new-chat-candidate__title">
                        <strong>{template.name}</strong>
                        <span>{t('newChat.useTemplate')}</span>
                      </div>
                      <small>{template.description}</small>
                    </div>
                    <Icon name="plus" size="sm" />
                  </button>
                ))}
              </div>
            </details>
          )}

          <div className="sand-new-chat-members" data-group={isCreatingGroup}>
            <div className="sand-new-chat-suggestions" data-testid="new-chat-human-candidates">
              <h2 className="sand-new-chat-section-label">{t('newChat.teamMembers')}</h2>
              {filteredHumans.length === 0 ? (
                <div className="sand-new-chat-empty">{t('newChat.noMatchingMembers')}</div>
              ) : (
                <div className="sand-new-chat-roster">
                  {filteredHumans.map((person) => (
                    <button
                      key={person.id}
                      type="button"
                      className="sand-new-chat-candidate"
                      data-testid={`new-chat-human-${person.id}`}
                      onClick={() => {
                        setRecipientHumanIds((prev) =>
                          prev.includes(person.id) ? prev : [...prev, person.id],
                        );
                        setQuery('');
                      }}
                    >
                      <span className="sand-speaker-dot" style={{ background: '#d97706' }}>
                        {person.display_name.slice(0, 1).toUpperCase()}
                      </span>
                      <div className="sand-new-chat-candidate__meta">
                        <div className="sand-new-chat-candidate__title">
                          <strong title={person.display_name}>{person.display_name}</strong>
                          <span>{person.employee_id}</span>
                        </div>
                        <small>
                          {person.role_title} · {person.department || '—'}
                        </small>
                      </div>
                      <Icon name="plus" size="sm" />
                    </button>
                  ))}
                </div>
              )}
            </div>
            <div className="sand-new-chat-suggestions">
              <h2 className="sand-new-chat-section-label">{t('newChat.availableMembers')}</h2>
              {filteredCandidates.length === 0 ? (
                <div className="sand-new-chat-empty">
                  {t(
                    query.trim() || selectableBots.length === 0
                      ? 'newChat.noMatchingBots'
                      : 'newChat.allJoined',
                  )}
                </div>
              ) : (
                <div className="sand-new-chat-roster">
                  {filteredCandidates.map((bot) => (
                    <button
                      key={bot.id}
                      type="button"
                      className="sand-new-chat-candidate"
                      data-testid={`new-chat-bot-${bot.id}`}
                      onClick={() => {
                        setRecipientIds((prev) => [...prev, bot.id]);
                        setQuery('');
                      }}
                    >
                      {bot.kind === 'personal' ? (
                        <AgentAvatar size="sm" name={bot.name} theme={state.theme} mood="smile" />
                      ) : (
                        <span
                          className="sand-speaker-dot"
                          style={{ background: bot.avatar_color || '#6366f1' }}
                        >
                          {bot.name.slice(0, 1).toUpperCase()}
                        </span>
                      )}
                      <div className="sand-new-chat-candidate__meta">
                        <div className="sand-new-chat-candidate__title">
                          <strong title={bot.name}>{bot.name}</strong>
                          <span title={`@${bot.handle}`}>@{bot.handle}</span>
                        </div>
                        {bot.description && (
                          <small title={bot.description}>{bot.description}</small>
                        )}
                      </div>
                      <Icon name="plus" size="sm" />
                    </button>
                  ))}
                </div>
              )}
            </div>
          </div>
        </div>
      </div>

      <ChatComposer
        draft={draft}
        onDraftChange={(val) => setDraft(val)}
        stagedAttachments={stagedAttachments}
        onRemoveAttachment={(localId) =>
          setStagedAttachments((prev) => prev.filter((item) => item.localId !== localId))
        }
        onPickFiles={() => void handlePickFiles()}
        onBrowserFilesSelected={(files) => void handleBrowserFiles(files)}
        attachmentNotice={attachmentNotice}
        onSend={() => void handleLaunch()}
        disabled={!canLaunch}
        busy={busy}
        placeholder={
          !canLaunch
            ? t('newChat.placeholderEmpty')
            : isCreatingGroup
              ? t('newChat.placeholderGroup')
              : t('newChat.placeholderDm', { name: selectedBots[0]?.name ?? '' })
        }
        activeModelLabel={activeModelLabel}
        canConfigureModels={isSysAdmin}
        onOpenModelSettings={() => runtime.openModal({ kind: 'settings', section: 'models' })}
      />
    </main>
  );
};
