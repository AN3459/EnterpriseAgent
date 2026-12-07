/**
 * Grok Bot `⌘K` Command Palette (`CommandPaletteModal`) for instant jumping across conversations,
 * assistant capabilities (Routines, Memories, Skills), Custom Model config, MCP, and Themes.
 */
import React, { useMemo, useState } from 'react';
import { resolvePrimaryBoroAgent, useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { canCreateTeamBot } from '../../bot-config-navigation/index.js';
import { Icon, IconButton } from '../../components/index.js';
import type { IconName } from '../../components/index.js';
import { useI18n } from '../../i18n/index.js';
import { editPaletteQuery, showPaletteNoMatches } from '../../transcript-row-actions/index.js';

interface CommandAction {
  id: string;
  label: string;
  hint: string;
  icon: IconName;
  run: () => void;
}

export const CommandPaletteModal: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const { t } = useI18n();
  const canCreate = canCreateTeamBot(state.authSession?.principal);
  const [query, setQuery] = useState('');
  const [activeIdx, setActiveIdx] = useState(0);

  const boro =
    state.agents.find((a) => a.id === state.selectedAgentId) ??
    resolvePrimaryBoroAgent(state.agents);

  const actions = useMemo<CommandAction[]>(() => {
    const list: CommandAction[] = [
      {
        id: 'primary-chat',
        label: t('palette.primaryChat'),
        hint: t('palette.primaryChatHint'),
        icon: 'chat-bubble',
        run: () => {
          runtime.openModal(null);
          void runtime.openPrimaryChat();
        },
      },
      {
        id: 'models',
        label: t('palette.models'),
        hint: state.daemonConfig?.provider.model ?? t('palette.modelsHint'),
        icon: 'sparkles',
        run: () => runtime.openModal({ kind: 'settings', section: 'models' }),
      },
      {
        id: 'theme',
        label: state.theme === 'dark' ? t('palette.themeToLight') : t('palette.themeToDark'),
        hint: t('palette.appearance'),
        icon: state.theme === 'dark' ? 'sun' : 'moon',
        run: () => {
          runtime.openModal(null);
          void runtime.toggleTheme();
        },
      },
    ];

    if (canCreate) {
      list.push({
        id: 'create-team-bot',
        label: t('teamBotCreation.title'),
        hint: t('teamBotCreation.paletteHint'),
        icon: 'plus',
        run: () => runtime.openModal({ kind: 'create-team-bot' }),
      });
    }

    const connectorAgent = boro?.kind === 'group' ? resolvePrimaryBoroAgent(state.agents) : boro;
    if (connectorAgent) {
      list.push({
        id: 'mcp',
        label: t('botConfig.tabs.connectors'),
        hint: connectorAgent.name,
        icon: 'sliders',
        run: () => runtime.openModal({ kind: 'bot-config', agentId: connectorAgent.id, initialTab: 'connectors' }),
      });
    }
    if (boro) {
      list.push(
        {
          id: 'routines',
          label: t('palette.routines'),
          hint: t('palette.tasks', { count: state.routines.length }),
          icon: 'clock',
          run: () =>
            runtime.openModal({
              kind: 'bot-config',
              agentId: boro.id,
              initialTab: 'automations',
            }),
        },
        {
          id: 'memories',
          label: t('palette.memories'),
          hint: t('palette.memoryEntries', { count: state.memories.length }),
          icon: 'brain',
          run: () =>
            runtime.openModal({
              kind: 'brain-doc',
              agentId: boro.id,
              docKind: 'memory',
            }),
        },
        {
          id: 'skills',
          label: t('palette.skills'),
          hint: t('palette.skillsEnabled', { count: boro.skill_names.length }),
          icon: 'lightbulb',
          run: () =>
            runtime.openModal({
              kind: 'bot-config',
              agentId: boro.id,
              initialTab: 'skills',
            }),
        },
      );
    }

    for (const r of state.routines) {
      list.push({
        id: `run-routine-${r.id}`,
        label: t('palette.runRoutine', { name: r.name }),
        hint: r.enabled ? t('palette.routine') : t('palette.paused'),
        icon: 'play',
        run: () => {
          runtime.openModal(null);
          void runtime.runRoutineNow(r);
        },
      });
    }

    return list;
  }, [
    boro,
    canCreate,
    runtime,
    state.agents,
    state.daemonConfig?.provider.model,
    state.memories.length,
    state.routines,
    state.theme,
    t,
  ]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return actions;
    return actions.filter(
      (a) => a.label.toLowerCase().includes(q) || a.hint.toLowerCase().includes(q),
    );
  }, [actions, query]);

  const clampedIdx = filtered.length > 0 ? activeIdx % filtered.length : 0;

  return (
    <div className="sand-dialog-scrim" onClick={() => runtime.openModal(null)}>
      <div
        className="sand-palette-dialog"
        role="dialog"
        aria-modal="true"
        aria-label={t('palette.aria')}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="sand-palette-search">
          <Icon name="magnifying-glass" size="md" />
          <input
            autoFocus
            placeholder={t('palette.searchPlaceholder')}
            value={query}
            onChange={(e) => editPaletteQuery(e.target.value, setQuery, () => setActiveIdx(0))}
            onKeyDown={(e) => {
              if (e.key === 'ArrowDown' && filtered.length > 0) {
                e.preventDefault();
                setActiveIdx((i) => (i + 1) % filtered.length);
              } else if (e.key === 'ArrowUp' && filtered.length > 0) {
                e.preventDefault();
                setActiveIdx((i) => (i - 1 + filtered.length) % filtered.length);
              } else if (e.key === 'Enter' && filtered[clampedIdx]) {
                e.preventDefault();
                filtered[clampedIdx].run();
              }
            }}
          />
          <IconButton
            icon="close"
            label={t('palette.close')}
            size="sm"
            onClick={() => runtime.openModal(null)}
          />
        </div>

        <div className="sand-palette-list" role="listbox">
          {showPaletteNoMatches({ hasResults: filtered.length > 0, query }) ? (
            <div className="sand-palette-empty">{t('palette.noMatches')}</div>
          ) : (
            filtered.map((item, idx) => (
              <button
                key={item.id}
                type="button"
                role="option"
                aria-selected={idx === clampedIdx}
                data-active={idx === clampedIdx}
                className="sand-palette-row"
                onMouseEnter={() => setActiveIdx(idx)}
                onClick={item.run}
              >
                <Icon name={item.icon} size="sm" />
                <span className="sand-palette-label">{item.label}</span>
                <span className="sand-palette-hint">{item.hint}</span>
              </button>
            ))
          )}
        </div>
      </div>
    </div>
  );
};
