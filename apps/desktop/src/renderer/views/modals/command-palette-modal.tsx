/**
 * Grok Bot `⌘K` Command Palette (`CommandPaletteModal`) for instant jumping across conversations,
 * assistant capabilities (Routines, Memories, Skills), Custom Model config, MCP, and Themes.
 */
import React, { useMemo, useState } from 'react';
import { resolvePrimaryBoroAgent, useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { Icon, IconButton } from '../../components/index.js';
import type { IconName } from '../../components/index.js';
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
  const [query, setQuery] = useState('');
  const [activeIdx, setActiveIdx] = useState(0);

  const boro =
    state.agents.find((a) => a.id === state.selectedAgentId) ??
    resolvePrimaryBoroAgent(state.agents);

  const actions = useMemo<CommandAction[]>(() => {
    const list: CommandAction[] = [
      {
        id: 'primary-chat',
        label: '回到 Boro 连续对话',
        hint: '主聊天窗口',
        icon: 'chat-bubble',
        run: () => {
          runtime.openModal(null);
          void runtime.openPrimaryChat();
        },
      },
      {
        id: 'models',
        label: '自定义大模型 / Provider 配置',
        hint: state.daemonConfig?.provider.model ?? 'DeepSeek / Mac Studio / OpenAI',
        icon: 'sparkles',
        run: () => runtime.openModal({ kind: 'settings', section: 'models' }),
      },
      {
        id: 'mcp',
        label: 'MCP 连接器与生命周期 Hooks',
        hint: `${state.mcpServers.length} 个连接器`,
        icon: 'sliders',
        run: () => runtime.openModal({ kind: 'settings', section: 'mcp' }),
      },
      {
        id: 'theme',
        label:
          state.theme === 'dark' ? '切换到浅色主题 (Sand Light)' : '切换到深色主题 (Sand Dark)',
        hint: '外观切换',
        icon: state.theme === 'dark' ? 'sun' : 'moon',
        run: () => {
          runtime.openModal(null);
          void runtime.toggleTheme();
        },
      },
    ];

    if (boro) {
      list.push(
        {
          id: 'routines',
          label: '管理定时任务 (Routines)',
          hint: `${state.routines.length} 个任务`,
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
          label: '查看长期记忆 (Memories)',
          hint: `${state.memories.length} 条记忆`,
          icon: 'brain',
          run: () =>
            runtime.openModal({
              kind: 'bot-config',
              agentId: boro.id,
              initialTab: 'memories',
            }),
        },
        {
          id: 'skills',
          label: '管理技能手册 (Skills)',
          hint: `${boro.skill_names.length} 项启用`,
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
        label: `立即运行定时任务：${r.name}`,
        hint: r.enabled ? '定时任务' : '已暂停',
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
    runtime,
    state.daemonConfig?.provider.model,
    state.mcpServers.length,
    state.memories.length,
    state.routines,
    state.theme,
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
        aria-label="快捷命令面板"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="sand-palette-search">
          <Icon name="magnifying-glass" size="md" />
          <input
            autoFocus
            placeholder="搜索功能、定时任务、长期记忆或切换大模型…"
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
            label="关闭命令面板"
            size="sm"
            onClick={() => runtime.openModal(null)}
          />
        </div>

        <div className="sand-palette-list" role="listbox">
          {showPaletteNoMatches({ hasResults: filtered.length > 0, query }) ? (
            <div className="sand-palette-empty">未找到匹配项</div>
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
