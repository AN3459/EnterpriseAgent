import React, { useEffect, useState } from 'react';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { CardBox, FieldRow } from '../../components/index.js';

type InfraSection = 'mcp' | 'hooks' | 'principals' | 'audit';

export const GlobalInfraModal: React.FC<{ initialSection?: InfraSection }> = ({
  initialSection = 'mcp',
}) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const [section, setSection] = useState<InfraSection>(initialSection);

  // MCP form
  const [mcpName, setMcpName] = useState('');
  const [mcpTransport, setMcpTransport] = useState<'stdio' | 'http'>('stdio');
  const [mcpTarget, setMcpTarget] = useState('');
  const [mcpArgs, setMcpArgs] = useState('');

  // Hook form
  const [hookName, setHookName] = useState('');
  const [hookEvent, setHookEvent] = useState('PreToolUse');
  const [hookMatcher, setHookMatcher] = useState('');
  const [hookCmd, setHookCmd] = useState('');

  // Principal form
  const [pId, setPId] = useState('');
  const [pName, setPName] = useState('');
  const [pEmail, setPEmail] = useState('');
  const [pRole, setPRole] = useState('');

  useEffect(() => {
    if (section === 'audit') {
      void runtime.refreshSentinelAudits(state.selectedSessionId ?? undefined);
    }
  }, [section, runtime, state.selectedSessionId]);

  const handleAddMcp = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!mcpName.trim() || !mcpTarget.trim()) return;
    try {
      await runtime.mainRpc.upsertMcpServer({
        name: mcpName.trim(),
        enabled: true,
        spec:
          mcpTransport === 'stdio'
            ? {
                transport: 'stdio',
                command: mcpTarget.trim(),
                args: mcpArgs.split(/\s+/).filter(Boolean),
                env: {},
              }
            : {
                transport: 'http',
                url: mcpTarget.trim(),
                headers: {},
              },
      });
      setMcpName('');
      setMcpTarget('');
      setMcpArgs('');
      await runtime.refreshGlobalIntegrations();
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    }
  };

  const handleAddHook = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!hookName.trim() || !hookCmd.trim()) return;
    try {
      await runtime.mainRpc.createLifecycleHook({
        name: hookName.trim(),
        event: hookEvent,
        tool_matcher: hookMatcher.trim() || null,
        command: hookCmd.trim(),
        webhook_url: null,
        enabled: true,
      });
      setHookName('');
      setHookMatcher('');
      setHookCmd('');
      await runtime.refreshGlobalIntegrations();
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    }
  };

  const handleAddPrincipal = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!pId.trim() || !pName.trim()) return;
    try {
      await runtime.mainRpc.upsertEnterprisePrincipal({
        id: pId.trim(),
        display_name: pName.trim(),
        email: pEmail.trim(),
        role_title: pRole.trim(),
      });
      const principals = await runtime.mainRpc.listEnterprisePrincipals();
      runtime.appStore.update((prev) => ({ ...prev, principals }));
      setPId('');
      setPName('');
      setPEmail('');
      setPRole('');
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    }
  };

  const handleDeletePrincipal = async (principalId: string) => {
    try {
      await runtime.mainRpc.deleteEnterprisePrincipal({ principalId });
      const principals = await runtime.mainRpc.listEnterprisePrincipals();
      runtime.appStore.update((prev) => ({ ...prev, principals }));
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <div className="modal-backdrop" onClick={() => runtime.openModal(null)}>
      <div className="modal-card modal-wide" onClick={(e) => e.stopPropagation()}>
        <div
          style={{
            display: 'flex',
            justifyContent: 'space-between',
            alignItems: 'center',
            marginBottom: '12px',
          }}
        >
          <h3 style={{ margin: 0 }}>Enterprise Infrastructure</h3>
          <div className="segmented">
            {(['mcp', 'hooks', 'principals', 'audit'] as InfraSection[]).map((tab) => (
              <button
                key={tab}
                type="button"
                className={`seg-btn ${section === tab ? 'active' : ''}`}
                onClick={() => setSection(tab)}
              >
                {tab.toUpperCase()}
              </button>
            ))}
          </div>
        </div>

        {section === 'mcp' && (
          <div style={{ display: 'flex', flexDirection: 'column', gap: '12px' }}>
            <CardBox title="Configured MCP Connectors">
              {state.mcpServers.length === 0 ? (
                <div style={{ fontSize: '12px', color: 'var(--text-faint)' }}>
                  No MCP servers configured.
                </div>
              ) : (
                state.mcpServers.map((status) => (
                  <div key={status.server.id} className="card-row-item">
                    <div
                      style={{
                        display: 'flex',
                        justifyContent: 'space-between',
                        alignItems: 'center',
                      }}
                    >
                      <div>
                        <strong>{status.server.name}</strong>{' '}
                        <span
                          className={status.connected ? 'badge badge-blue' : 'badge badge-amber'}
                        >
                          {status.connected ? `${status.tools.length} tools` : 'disconnected'}
                        </span>
                      </div>
                      <div style={{ display: 'flex', gap: '6px' }}>
                        <button
                          type="button"
                          className="btn-outline-sm"
                          onClick={() =>
                            void runtime.mainRpc
                              .refreshMcpServer({ serverId: status.server.id })
                              .then(() => runtime.refreshGlobalIntegrations())
                          }
                        >
                          Reconnect
                        </button>
                        <button
                          type="button"
                          className="btn-danger-sm"
                          onClick={() =>
                            void runtime.mainRpc
                              .deleteMcpServer({ serverId: status.server.id })
                              .then(() => runtime.refreshGlobalIntegrations())
                          }
                        >
                          Remove
                        </button>
                      </div>
                    </div>
                    {status.error && (
                      <div style={{ fontSize: '11px', color: 'var(--danger)', marginTop: '4px' }}>
                        {status.error}
                      </div>
                    )}
                  </div>
                ))
              )}
            </CardBox>

            <CardBox title="Add MCP Connector">
              <form
                onSubmit={(e) => void handleAddMcp(e)}
                style={{ display: 'flex', flexDirection: 'column', gap: '8px' }}
              >
                <div className="row-3">
                  <FieldRow label="Name">
                    <input
                      className="input"
                      placeholder="github"
                      value={mcpName}
                      onChange={(e) => setMcpName(e.target.value)}
                    />
                  </FieldRow>
                  <FieldRow label="Transport">
                    <select
                      className="input"
                      value={mcpTransport}
                      onChange={(e) => setMcpTransport(e.target.value as 'stdio' | 'http')}
                    >
                      <option value="stdio">stdio</option>
                      <option value="http">http</option>
                    </select>
                  </FieldRow>
                  <FieldRow label={mcpTransport === 'stdio' ? 'Command' : 'URL'}>
                    <input
                      className="input"
                      placeholder={mcpTransport === 'stdio' ? 'npx' : 'http://127.0.0.1:8888/mcp'}
                      value={mcpTarget}
                      onChange={(e) => setMcpTarget(e.target.value)}
                    />
                  </FieldRow>
                </div>
                {mcpTransport === 'stdio' && (
                  <FieldRow label="Arguments (space-separated)">
                    <input
                      className="input"
                      placeholder="-y @modelcontextprotocol/server-github"
                      value={mcpArgs}
                      onChange={(e) => setMcpArgs(e.target.value)}
                    />
                  </FieldRow>
                )}
                <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
                  <button type="submit" className="btn-primary-sm">
                    Connect Server
                  </button>
                </div>
              </form>
            </CardBox>
          </div>
        )}

        {section === 'hooks' && (
          <div style={{ display: 'flex', flexDirection: 'column', gap: '12px' }}>
            <CardBox title="Lifecycle Hooks">
              {state.hooks.length === 0 ? (
                <div style={{ fontSize: '12px', color: 'var(--text-faint)' }}>
                  No lifecycle hooks configured.
                </div>
              ) : (
                state.hooks.map((hook) => (
                  <div key={hook.id} className="card-row-item">
                    <div
                      style={{
                        display: 'flex',
                        justifyContent: 'space-between',
                        alignItems: 'center',
                      }}
                    >
                      <div>
                        <strong>{hook.name}</strong>{' '}
                        <span className="badge badge-neutral">{hook.event}</span>
                        {hook.tool_matcher && (
                          <span className="badge badge-blue" style={{ marginLeft: '6px' }}>
                            {hook.tool_matcher}
                          </span>
                        )}
                      </div>
                      <button
                        type="button"
                        className="btn-danger-sm"
                        onClick={() =>
                          void runtime.mainRpc
                            .deleteLifecycleHook({ hookId: hook.id })
                            .then(() => runtime.refreshGlobalIntegrations())
                        }
                      >
                        Delete
                      </button>
                    </div>
                    <div
                      style={{
                        fontSize: '11px',
                        fontFamily: 'var(--font-mono)',
                        color: 'var(--text-dim)',
                        marginTop: '4px',
                      }}
                    >
                      {hook.command ?? hook.webhook_url}
                    </div>
                  </div>
                ))
              )}
            </CardBox>

            <CardBox title="Add Hook Rule">
              <form
                onSubmit={(e) => void handleAddHook(e)}
                style={{ display: 'flex', flexDirection: 'column', gap: '8px' }}
              >
                <div className="row-3">
                  <FieldRow label="Name">
                    <input
                      className="input"
                      placeholder="Cargo Check Guard"
                      value={hookName}
                      onChange={(e) => setHookName(e.target.value)}
                    />
                  </FieldRow>
                  <FieldRow label="Event">
                    <select
                      className="input"
                      value={hookEvent}
                      onChange={(e) => setHookEvent(e.target.value)}
                    >
                      <option value="PreToolUse">PreToolUse</option>
                      <option value="PostToolUse">PostToolUse</option>
                      <option value="SessionStart">SessionStart</option>
                      <option value="Stop">Stop</option>
                    </select>
                  </FieldRow>
                  <FieldRow label="Tool Matcher">
                    <input
                      className="input"
                      placeholder="Write|Shell"
                      value={hookMatcher}
                      onChange={(e) => setHookMatcher(e.target.value)}
                    />
                  </FieldRow>
                </div>
                <FieldRow label="Shell Command">
                  <input
                    className="input"
                    placeholder="echo Tool invoked >> /tmp/ea-hooks.log"
                    value={hookCmd}
                    onChange={(e) => setHookCmd(e.target.value)}
                  />
                </FieldRow>
                <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
                  <button type="submit" className="btn-primary-sm">
                    Save Hook
                  </button>
                </div>
              </form>
            </CardBox>
          </div>
        )}

        {section === 'principals' && (
          <div style={{ display: 'flex', flexDirection: 'column', gap: '12px' }}>
            <CardBox title="Enterprise Identity Directory (SQLite)">
              {state.principals.map((p) => (
                <div key={p.id} className="card-row-item">
                  <div
                    style={{
                      display: 'flex',
                      justifyContent: 'space-between',
                      alignItems: 'center',
                    }}
                  >
                    <div>
                      <strong>{p.display_name}</strong>{' '}
                      <span className="badge badge-neutral">{p.id}</span>
                      <div style={{ fontSize: '11px', color: 'var(--text-dim)', marginTop: '2px' }}>
                        {p.role_title} · {p.email}
                      </div>
                    </div>
                    {state.principals.length > 1 && p.id !== state.activePrincipalId && (
                      <button
                        type="button"
                        className="btn-danger-sm"
                        onClick={() => void handleDeletePrincipal(p.id)}
                      >
                        Remove
                      </button>
                    )}
                  </div>
                </div>
              ))}
            </CardBox>

            <CardBox title="Add / Update Principal">
              <form
                onSubmit={(e) => void handleAddPrincipal(e)}
                style={{ display: 'flex', flexDirection: 'column', gap: '8px' }}
              >
                <div className="row-2">
                  <FieldRow label="Principal ID">
                    <input
                      className="input"
                      placeholder="usr_david"
                      value={pId}
                      onChange={(e) => setPId(e.target.value)}
                    />
                  </FieldRow>
                  <FieldRow label="Display Name">
                    <input
                      className="input"
                      placeholder="David Kim"
                      value={pName}
                      onChange={(e) => setPName(e.target.value)}
                    />
                  </FieldRow>
                </div>
                <div className="row-2">
                  <FieldRow label="Email">
                    <input
                      className="input"
                      placeholder="david@enterprise.local"
                      value={pEmail}
                      onChange={(e) => setPEmail(e.target.value)}
                    />
                  </FieldRow>
                  <FieldRow label="Role Title">
                    <input
                      className="input"
                      placeholder="Platform Engineer"
                      value={pRole}
                      onChange={(e) => setPRole(e.target.value)}
                    />
                  </FieldRow>
                </div>
                <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
                  <button type="submit" className="btn-primary-sm">
                    Save Principal
                  </button>
                </div>
              </form>
            </CardBox>
          </div>
        )}

        {section === 'audit' && (
          <CardBox
            title="Sentinel Policy & Approval Audit Trail"
            action={
              <button
                type="button"
                className="btn-outline-sm"
                onClick={() => void runtime.refreshSentinelAudits()}
              >
                All Sessions
              </button>
            }
          >
            {state.audits.length === 0 ? (
              <div style={{ fontSize: '12px', color: 'var(--text-faint)' }}>
                No sentinel audit events recorded yet.
              </div>
            ) : (
              <div
                style={{
                  maxHeight: '340px',
                  overflow: 'auto',
                  display: 'flex',
                  flexDirection: 'column',
                  gap: '6px',
                }}
              >
                {state.audits.map((a) => (
                  <div key={a.id} className="card-row-item">
                    <div style={{ display: 'flex', justifyContent: 'space-between' }}>
                      <span>
                        <strong>{a.actor}</strong> · {a.category}
                      </span>
                      <span className="badge badge-neutral">{a.decision}</span>
                    </div>
                    <div style={{ fontSize: '11px', color: 'var(--text-dim)', marginTop: '3px' }}>
                      {a.target} — {a.reason}
                    </div>
                  </div>
                ))}
              </div>
            )}
          </CardBox>
        )}

        <div style={{ display: 'flex', justifyContent: 'flex-end', marginTop: '12px' }}>
          <button type="button" className="btn-outline-sm" onClick={() => runtime.openModal(null)}>
            Close
          </button>
        </div>
      </div>
    </div>
  );
};
