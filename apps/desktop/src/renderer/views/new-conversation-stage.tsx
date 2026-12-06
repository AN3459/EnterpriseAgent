/**
 * Inline New Conversation & Group Creation Stage (`sand-new-chat-stage`),
 * modeled faithfully on `grok-bot-client-source/src/renderer/chat-new-conversation/group.ts`.
 * Lets the user pick 1 Bot (opens/continues 1:1 chat) or 2+ Bots (auto-creates Group Chat + sends first turn)
 * using the `To:` recipient token bar + unified bottom composer with attachment upload!
 */
import React, { useEffect, useMemo, useRef, useState } from 'react';
import type {
  AgentProfile,
  BotTemplateRecipe,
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

  const selectableBots = useMemo(
    () => state.agents.filter((a) => a.kind !== 'group'),
    [state.agents],
  );

  const [recipientIds, setRecipientIds] = useState<string[]>([]);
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

  const isCreatingGroup = selectedBots.length >= 2;
  const resolvedPrimaryId =
    primaryId && recipientIds.includes(primaryId) ? primaryId : (recipientIds[0] ?? null);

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
    if (recipientIds.length === 0 || busy) return;
    setBusy(true);
    try {
      await runtime.launchConversationFromComposer({
        recipientAgentIds: recipientIds,
        groupName: isCreatingGroup ? groupName : undefined,
        primaryAgentId: isCreatingGroup ? resolvedPrimaryId : undefined,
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
      className="sand-chat-main"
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
        <div className="sand-chat-header__identity">
          {isCreatingGroup ? (
            <GroupAvatar members={selectedBots} theme={state.theme} size="sm" />
          ) : selectedBots[0] ? (
            selectedBots[0].kind === 'personal' ? (
              <AgentAvatar size="sm" name={selectedBots[0].name} theme={state.theme} mood="smile" />
            ) : (
              <span
                className="sand-speaker-dot"
                style={{ background: selectedBots[0].avatar_color || '#6366f1' }}
              >
                {selectedBots[0].name.slice(0, 1).toUpperCase()}
              </span>
            )
          ) : (
            <span className="sand-group-header-icon">
              <Icon name="pencil-square" size="sm" />
            </span>
          )}
          <div className="sand-title-text">
            <span className="sand-title-name">
              {isCreatingGroup
                ? groupName.trim() || t('sidebar.newGroupTitle')
                : t('newChat.title')}
            </span>
            <span className="sand-title-sub">
              {selectedBots.length === 0
                ? t('newChat.subtitleEmpty')
                : isCreatingGroup
                  ? t('newChat.subtitleGroup', { count: selectedBots.length })
                  : t('newChat.subtitleDm', { name: selectedBots[0]?.name ?? '' })}
            </span>
          </div>
        </div>

        <div className="sand-chat-header__controls">
          {isCreatingGroup && (
            <button
              type="button"
              className="sand-btn"
              data-size="sm"
              data-variant="primary"
              disabled={busy}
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

      {/* `To:` Recipient bar modeled on Grok Bot's new-chat / new-group header */}
      <div className="sand-new-chat-to-bar">
        <span className="sand-new-chat-to-label">{t('newChat.sendTo')}</span>
        <div className="sand-new-chat-to-tokens">
          {selectedBots.map((bot) => (
            <span key={bot.id} className="sand-recipient-pill">
              <span
                className="sand-recipient-pill__dot"
                style={{
                  background: bot.kind === 'personal' ? '#1884fc' : bot.avatar_color || '#6366f1',
                }}
              />
              <span>{bot.name}</span>
              <button
                type="button"
                aria-label={t('newChat.remove', { name: bot.name })}
                onClick={() => setRecipientIds((prev) => prev.filter((id) => id !== bot.id))}
              >
                <Icon name="close" size="xs" />
              </button>
            </span>
          ))}
          <input
            type="text"
            className="sand-new-chat-to-input"
            placeholder={
              selectedBots.length === 0 ? t('newChat.searchEmpty') : t('newChat.searchMore')
            }
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
        </div>
      </div>

      <div className="sand-new-chat-workspace-bar">
        <span className="sand-new-chat-to-label">{t('workspace.label')}</span>
        <select
          className="sand-new-chat-workspace-select"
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
        {isLocalDaemon && (
          <button
            type="button"
            className="sand-btn"
            data-size="sm"
            onClick={() => void handleBrowseLocalWorkspace()}
          >
            {t('workspace.browseLocal')}
          </button>
        )}
        {!isLocalDaemon && (
          <div className="sand-new-chat-workspace-custom">
            <input
              type="text"
              placeholder={t('workspace.customPlaceholder')}
              value={customWorkspacePath}
              onChange={(e) => setCustomWorkspacePath(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter') {
                  e.preventDefault();
                  handleApplyCustomWorkspace();
                }
              }}
            />
            <button
              type="button"
              className="sand-btn"
              data-size="sm"
              disabled={!customWorkspacePath.trim()}
              onClick={handleApplyCustomWorkspace}
            >
              {t('workspace.usePath')}
            </button>
          </div>
        )}
        <span className="sand-new-chat-workspace-hint">
          {workspaceLoading
            ? t('workspace.loading')
            : isLocalDaemon
              ? t('workspace.localHint')
              : t('workspace.remoteHint')}
        </span>
      </div>

      {state.activeRepoPeers.length > 0 && (
        <RepoPeerActivityBanner
          peers={state.activeRepoPeers}
          onSwitchSession={(sid) => void runtime.selectSession(sid)}
        />
      )}

      {/* Group configuration strip appears organically as soon as >=2 Bots are chosen */}
      {isCreatingGroup && (
        <div className="sand-new-group-bar">
          <input
            type="text"
            className="sand-new-group-name-input"
            placeholder={t('newChat.groupNamePlaceholder', {
              name: buildDefaultGroupName(selectedBots.map((b) => b.name)),
            })}
            value={groupName}
            onChange={(e) => setGroupName(e.target.value)}
          />
          <div className="sand-new-group-lead-strip">
            <span className="sand-new-group-lead-label">{t('newChat.lead')}</span>
            {selectedBots.map((bot) => (
              <button
                key={bot.id}
                type="button"
                className="sand-lead-choice-pill"
                data-active={resolvedPrimaryId === bot.id}
                onClick={() => setPrimaryId(bot.id)}
              >
                @{bot.handle}
              </button>
            ))}
          </div>
        </div>
      )}

      {templates.length > 0 && (
        <div className="sand-new-chat-suggestions">
          <div className="sand-new-chat-section-label">{t('newChat.templates')}</div>
          <div style={{ fontSize: '12px', color: 'var(--sand-text-secondary)', marginBottom: '8px' }}>
            {t('newChat.templatesDesc')}
          </div>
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
                  <div style={{ display: 'flex', alignItems: 'center', gap: '6px' }}>
                    <strong>{template.name}</strong>
                    <span>{t('newChat.useTemplate')}</span>
                  </div>
                  <small>{template.description}</small>
                </div>
                <Icon name="plus" size="sm" />
              </button>
            ))}
          </div>
        </div>
      )}

      <div className="sand-new-chat-body">
        <div className="sand-new-chat-suggestions">
          <div className="sand-new-chat-section-label">
            {filteredCandidates.length > 0 ? t('newChat.availableMembers') : t('newChat.allJoined')}
          </div>
          <div className="sand-new-chat-roster">
            {filteredCandidates.map((bot) => (
              <button
                key={bot.id}
                type="button"
                className="sand-new-chat-candidate"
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
                  <div style={{ display: 'flex', alignItems: 'center', gap: '6px' }}>
                    <strong>{bot.name}</strong>
                    <span>@{bot.handle}</span>
                  </div>
                  {bot.description && <small>{bot.description}</small>}
                </div>
                <Icon name="plus" size="sm" />
              </button>
            ))}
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
        disabled={recipientIds.length === 0}
        busy={busy}
        placeholder={
          recipientIds.length === 0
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
