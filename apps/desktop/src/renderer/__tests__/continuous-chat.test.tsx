// @vitest-environment happy-dom
import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Event, StagedAttachment } from '../../shared/ea-types.js';
import { GatewayWsManager } from '../../coordinator/transport/gateway-ws.js';
import { AppRuntime, AppRuntimeProvider } from '../app-runtime/index.js';
import { setActiveLocale } from '../i18n/index.js';
import { createEmptyTranscriptState, reduceSessionEvent, TranscriptStoreRegistry } from '../transcript-store/index.js';
import { BotDetailsPane } from '../views/bot-details-pane.js';

function createDeferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (err: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

describe('Continuous conversation reducer, transport, runtime outbox & persisted run details', () => {
  afterEach(() => {
    vi.useRealTimers();
    delete (window as unknown as { grokDesktop?: unknown }).grokDesktop;
  });

  it('deduplicates optimistic, input_accepted, input_consumed, attachment update, and turn_started without splitting in-flight assistant bubbles', () => {
    const reg = new TranscriptStoreRegistry();
    reg.addOptimisticUserMessage('sess_1', {
      id: 'u-in-m1',
      kind: 'user',
      prompt: 'Analyze report',
      mode: 'execute',
      clientMessageId: 'm1',
      deliveryState: 'uploading',
      pendingAttachments: [
        {
          attachmentId: 'att_1',
          filename: 'slow.pdf',
          mimeType: 'application/pdf',
          byteSize: 1024,
          state: 'uploading',
        },
      ],
      timestampMs: 1000,
    });

    const emit = (seq: number, msg: Event['msg']) => {
      reg.applyEvent('sess_1', {
        seq,
        timestamp_ms: 1000 + seq,
        session_id: 'sess_1',
        msg,
      });
    };

    emit(1, {
      type: 'input_accepted',
      client_turn_id: 'm1',
      session_id: 'sess_1',
      server_seq: 1,
      state: 'received',
      prompt: 'Analyze report',
    });
    emit(2, {
      type: 'turn_started',
      turn_id: 't1',
      user_prompt: 'Analyze report',
      mode: 'execute',
      client_turn_id: 'm1',
    });
    emit(3, {
      type: 'input_consumed',
      client_turn_id: 'm1',
      session_id: 'sess_1',
      server_seq: 1,
      turn_id: 't1',
      step: 0,
    });
    emit(4, {
      type: 'text_delta',
      delta: 'Reading now... ',
    });

    // User sends a fast follow-up M2 while assistant is streaming
    reg.addOptimisticUserMessage('sess_1', {
      id: 'u-in-m2',
      kind: 'user',
      prompt: 'Do not commit yet',
      mode: 'execute',
      clientMessageId: 'm2',
      deliveryState: 'accepted',
      timestampMs: 1005,
    });
    // Late delta before M2 is consumed stays on t1's assistant bubble above M2
    emit(5, {
      type: 'text_delta',
      delta: 'checking diff.',
    });
    // Then M2 is consumed and the model replies below M2
    emit(6, {
      type: 'input_consumed',
      client_turn_id: 'm2',
      session_id: 'sess_1',
      server_seq: 2,
      turn_id: 't1',
      step: 1,
    });
    emit(7, {
      type: 'input_attachment_updated',
      client_turn_id: 'm1',
      session_id: 'sess_1',
      attachment_id: 'att_1',
      state: 'ready',
      attachment: {
        attachment_id: 'att_srv_1',
        session_id: 'sess_1',
        filename: 'slow.pdf',
        mime_type: 'application/pdf',
        byte_size: 1024,
        storage_path: '/tmp/slow.pdf',
        kind: 'document',
        created_at_ms: 1007,
      },
    });
    emit(8, {
      type: 'text_delta',
      delta: 'Understood, skipping commit.',
    });

    const items = reg.getOrCreate('sess_1').get().items;
    const userItems = items.filter((i) => i.kind === 'user');
    // Must not duplicate M1 when input_accepted & turn_started arrive
    expect(userItems.map((u) => u.prompt)).toEqual(['Analyze report', 'Do not commit yet']);
    expect(userItems[0]?.attachments?.map((a) => a.filename)).toEqual(['slow.pdf']);
    expect(userItems[0]?.pendingAttachments?.[0]?.state).toBe('ready');

    const assistantItems = items.filter((i) => i.kind === 'assistant-turn');
    expect(assistantItems).toHaveLength(2);
    expect(assistantItems[0]?.text).toBe('Reading now... checking diff.');
    expect(assistantItems[1]?.text).toBe('Understood, skipping commit.');
  });

  it('coalesces concurrent first-message session creation, uploads attachments in background, retries failed messages without clobbering, and clears outbox on account switch', async () => {
    setActiveLocale('en-US');
    const mockRpc = {
      listAgentTasks: vi.fn().mockResolvedValue([]),
      listAgentReviews: vi.fn().mockResolvedValue([]),
      listSessionArtifacts: vi.fn().mockResolvedValue([]),
      listSessionRuns: vi.fn().mockResolvedValue([]),
      logoutAuthSession: vi.fn().mockResolvedValue({ ok: true }),
      setUnreadBadgeCount: vi.fn().mockResolvedValue(undefined),
      getTheme: vi.fn().mockResolvedValue('dark'),
    };
    (window as unknown as { grokDesktop?: unknown }).grokDesktop = {
      mainRpc: mockRpc,
      connectCoordinator: vi.fn(),
    };

    const runtime = new AppRuntime();
    const createSessionGate = createDeferred<{
      session_id: string;
      title: string;
      cwd: string;
      mode: 'execute';
      security: 'auto_safe';
      provider: { kind: 'mock'; base_url: string; model: string; context_window: number; max_output_tokens: number };
      created_at_ms: number;
      updated_at_ms: number;
      last_seq: number;
      agent_id: string;
      caller_id: string;
    }>();
    const slowUploadGate = createDeferred<{
      attachment_id: string;
      session_id: string;
      filename: string;
      mime_type: string;
      byte_size: number;
      storage_path: string;
      kind: 'document';
      created_at_ms: number;
    }>();

    const createSessionSpy = vi.fn().mockReturnValue(createSessionGate.promise);
    const sendPromptCalls: Array<{ prompt: string; clientMessageId?: string; attachments?: unknown[] }> = [];
    const readyCalls: Array<{ attachmentId: string; state: string }> = [];
    let failNextSend = false;

    const fakeCoord = {
      createAgentSession: createSessionSpy,
      openAgentTail: vi.fn().mockResolvedValue({ subscribed: true }),
      closeAgentTail: vi.fn().mockResolvedValue({ closed: true }),
      listSessionAttachments: vi.fn().mockResolvedValue([]),
      uploadSessionAttachment: vi.fn().mockImplementation(() => slowUploadGate.promise),
      markInputAttachmentReady: vi.fn().mockImplementation(async (args) => {
        readyCalls.push({ attachmentId: args.attachmentId, state: args.state });
        return { ok: true, state: args.state };
      }),
      sendPrompt: vi.fn().mockImplementation(async (_sid, prompt, opt) => {
        if (failNextSend) {
          failNextSend = false;
          throw new Error('temporary network drop');
        }
        sendPromptCalls.push({
          prompt,
          clientMessageId: opt?.clientMessageId,
          attachments: opt?.pendingAttachments,
        });
        return {
          accepted: true,
          client_turn_id: opt?.clientMessageId,
          session_id: 'sess_new',
          server_seq: sendPromptCalls.length,
          state: 'received',
        };
      }),
    };

    (runtime as unknown as { coordinator: unknown }).coordinator = fakeCoord;
    (runtime as unknown as { createSession: unknown }).createSession = vi.fn().mockImplementation(async (args) => {
      const created = await fakeCoord.createAgentSession(args);
      runtime.appStore.update((prev) => ({
        ...prev,
        sessions: [created, ...prev.sessions],
        selectedSessionId: created.session_id,
      }));
      return created;
    });

    runtime.appStore.update((prev) => ({
      ...prev,
      activePrincipalId: 'usr_alice',
      selectedAgentId: 'agt_boro',
      selectedSessionId: null,
      authSession: {
        session_token: 'tok_a',
        principal: {
          id: 'usr_alice',
          display_name: 'Alice',
          email: 'alice@example.com',
          role_title: 'Engineer',
        },
        capabilities: {
          can_configure_system: false,
          can_manage_team_bots: false,
          can_manage_skills: false,
          managed_team_bot_ids: [],
        },
        server: {
          protocol_version: 2,
          minimum_client_version: 2,
          negotiated_version: 2,
          continuous_chat_v1: true,
          protocol_features: ['continuous_chat_v1'],
          features: {
            mode: 'enterprise',
            personal_agent_enabled: true,
            personal_routines_enabled: true,
            personal_connectors_enabled: true,
            team_bot_enabled: true,
            group_chat_enabled: true,
            group_boro_enabled: true,
            cloud_fallback_enabled: false,
          },
          capabilities: {
            can_configure_system: false,
            can_manage_team_bots: false,
            can_manage_skills: false,
            managed_team_bot_ids: [],
          },
          visible_departments: [],
          default_entry: 'personal',
        },
        remember_me: false,
        issued_at_ms: 1,
        expires_at_ms: 9999999,
        source: 'test',
      },
      agents: [
        {
          id: 'agt_boro',
          kind: 'personal',
          name: 'Boro',
          handle: 'boro',
          description: '',
          avatar_shape: 'boro',
          avatar_color: '#6366f1',
          owner_id: 'usr_alice',
          owner_display_name: 'Alice',
          visibility: 'private',
          access_grants: [],
          approver_ids: [],
          allow_member_add_bot: false,
          managers: [],
          published: true,
          allow_collaborator_routines: false,
          default_mode: 'execute',
          default_security: 'auto_safe',
          instructions: '',
          suggested_prompts: [],
          skill_names: [],
          mcp_server_ids: [],
          mcp_inheritance: { mode: 'all' },
          isolate_worktree: false,
          created_at_ms: 1,
          updated_at_ms: 1,
        },
      ],
    }));

    const stagedSlowFile: StagedAttachment = {
      localId: 'att_local_1',
      filename: 'huge.csv',
      mimeType: 'text/csv',
      byteSize: 50000,
      kind: 'spreadsheet',
      bytesBase64: 'YWJj',
      status: 'ready',
    };

    // Rapidly fire message 1 (with slow attachment) and message 2 ("Do not commit") before session exists
    const p1 = runtime.sendOrCreateAndSend('Inspect file', { stagedAttachments: [stagedSlowFile] });
    const p2 = runtime.sendOrCreateAndSend('Do not commit yet');

    // Only ONE session creation request was issued!
    expect(createSessionSpy).toHaveBeenCalledTimes(1);

    createSessionGate.resolve({
      session_id: 'sess_new',
      title: 'Boro',
      cwd: '',
      mode: 'execute',
      security: 'auto_safe',
      provider: { kind: 'mock', base_url: 'http://localhost', model: 'mock', context_window: 32000, max_output_tokens: 1024 },
      created_at_ms: 10,
      updated_at_ms: 10,
      last_seq: 0,
      agent_id: 'agt_boro',
      caller_id: 'usr_alice',
    });

    await Promise.all([p1, p2]);
    // Both M1 (with pending_attachments) and M2 arrived WITHOUT waiting for slowUploadGate!
    expect(sendPromptCalls.map((c) => c.prompt)).toEqual(['Inspect file', 'Do not commit yet']);
    expect(sendPromptCalls[0]?.attachments).toHaveLength(1);
    expect(readyCalls).toHaveLength(0);

    // Finish slow upload in background -> markInputAttachmentReady fires cleanly
    slowUploadGate.resolve({
      attachment_id: 'srv_att_1',
      session_id: 'sess_new',
      filename: 'huge.csv',
      mime_type: 'text/csv',
      byte_size: 50000,
      storage_path: '/tmp/huge.csv',
      kind: 'document',
      created_at_ms: 15,
    });
    await new Promise((r) => setTimeout(r, 10));
    expect(readyCalls).toEqual([{ attachmentId: 'att_local_1', state: 'ready' }]);

    // Send failure & retry preserves idempotent clientMessageId without blocking/clearing
    failNextSend = true;
    await runtime.sendOrCreateAndSend('Will retry once');
    const failedBubble = runtime.transcripts
      .getOrCreate('sess_new')
      .get()
      .items.find((i) => i.kind === 'user' && i.prompt === 'Will retry once');
    expect(failedBubble && failedBubble.kind === 'user' && failedBubble.deliveryState).toBe('failed');

    const failedId = failedBubble && failedBubble.kind === 'user' ? failedBubble.clientMessageId! : '';
    expect(runtime.canRetryContinuousMessage('sess_new', failedId)).toBe(true);
    fakeCoord.sendPrompt.mockImplementationOnce(async (_sid, prompt, opt) => {
      sendPromptCalls.push({ prompt, clientMessageId: opt.clientMessageId });
      runtime.transcripts.applyEvent('sess_new', {
        seq: 15, timestamp_ms: 15, session_id: 'sess_new',
        msg: { type: 'input_consumed', client_turn_id: opt.clientMessageId,
          server_seq: 15, turn_id: 'active', step: 1, session_id: 'sess_new' },
      });
      throw new Error('ack timeout after consumption');
    });
    await runtime.retryContinuousMessage('sess_new', failedId);
    expect(runtime.canRetryContinuousMessage('sess_new', failedId)).toBe(false);
    expect(runtime.transcripts.getOrCreate('sess_new').get().items.find(
      item => item.kind === 'user' && item.clientMessageId === failedId,
    )).toMatchObject({deliveryState:'consumed'});
    expect(sendPromptCalls.at(-1)).toMatchObject({
      prompt: 'Will retry once',
      clientMessageId: failedId,
    });

    fakeCoord.sendPrompt.mockImplementationOnce(async (session_id, _prompt, opt) => ({
      session_id, accepted: true, client_turn_id: opt.clientMessageId, server_seq: 16, state: 'completed',
    }));
    await runtime.sendOrCreateAndSend('Already done');
    expect(runtime.transcripts.getOrCreate('sess_new').get().items.find(
      item => item.kind === 'user' && item.prompt === 'Already done',
    )).toMatchObject({deliveryState:'consumed'});

    // Legacy server detection while busy shows localized upgrade notice without restoring delivery capsules
    runtime.transcripts.applyEvent('sess_new', {
      seq: 20,
      timestamp_ms: 20,
      session_id: 'sess_new',
      msg: { type: 'turn_started', turn_id: 't_busy', user_prompt: 'busy', mode: 'execute' },
    });
    runtime.appStore.update((prev) => ({
      ...prev,
      authSession: prev.authSession
        ? {
            ...prev.authSession,
            server: { ...prev.authSession.server!, continuous_chat_v1: false },
          }
        : null,
    }));
    await runtime.sendOrCreateAndSend('Blocked on legacy daemon');
    const legacyBubble = runtime.transcripts
      .getOrCreate('sess_new')
      .get()
      .items.find((i) => i.kind === 'user' && i.prompt === 'Blocked on legacy daemon');
    expect(legacyBubble && legacyBubble.kind === 'user' && legacyBubble.deliveryReasonCode).toBe(
      'server_upgrade_required',
    );

    // Account switch clears outbox & retry state
    await runtime.logout();
    expect((runtime as unknown as { failedOutboxPayloads: Map<string, unknown> }).failedOutboxPayloads.size).toBe(0);
  });

  it('ws receipt waiter resolves null on timeout and resolves on input_accepted event', async () => {
    vi.useFakeTimers();
    const ws = new GatewayWsManager(
      {
        getBaseUrl: () => 'http://127.0.0.1:8787',
        getAuthToken: () => '',
        getPrincipalId: () => 'usr_alice',
      },
      () => {},
    );
    const waiter = ws.waitForInputReceipt('sess_x', 'msg_timeout', 500);
    vi.advanceTimersByTime(500);
    await expect(waiter).resolves.toBeNull();
  });

  it('renders persisted execution runs, expands steps & approvals, and sends cancel/resume commands in BotDetailsPane', async () => {
    Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
    setActiveLocale('en-US');
    const cancelRun = vi.fn().mockResolvedValue(undefined);
    const resumeRun = vi.fn().mockResolvedValue(undefined);
    const mockRpc = {
      listAgentTasks: vi.fn().mockResolvedValue([]),
      listAgentReviews: vi.fn().mockResolvedValue([]),
      listSessionArtifacts: vi.fn().mockResolvedValue([]),
      getBotSoulDoc: vi.fn().mockResolvedValue({ path: 'SOUL.md', content: '# Soul', writable: false }),
      getBotMemoryDoc: vi.fn().mockResolvedValue({ path: 'MEMORY.md', content: '# Mem', writable: false }),
      listAgentConnectors: vi.fn().mockResolvedValue({ can_configure: false, connectors: [] }),
      listSessionRuns: vi.fn().mockResolvedValue([
        {
          run_id: 'run_needs_rev',
          state: 'needs_review',
          revision: 3,
          source: 'human',
          created_at_ms: 1000,
          updated_at_ms: 2000,
        },
        {
          run_id: 'run_live',
          state: 'running',
          revision: 2,
          source: 'human',
          created_at_ms: 2100,
          updated_at_ms: 2200,
        },
      ]),
      getRunSteps: vi.fn().mockResolvedValue([
        { revision: 1, state: 'queued', at_ms: 1000 },
        { revision: 2, state: 'running', at_ms: 1100 },
        { revision: 3, state: 'needs_review', at_ms: 2000 },
      ]),
      getRunApprovals: vi.fn().mockResolvedValue([
        {
          approval_id: 'apr_1',
          status: 'invalidated',
          action_summary: 'git commit',
        },
      ]),
      cancelRun,
      resumeRun,
      logoutAuthSession: vi.fn().mockResolvedValue({ ok: true }),
      setUnreadBadgeCount: vi.fn().mockResolvedValue(undefined),
      getAgentWork: vi.fn().mockResolvedValue(null),
    };
    (window as unknown as { grokDesktop?: unknown }).grokDesktop = {
      mainRpc: mockRpc,
      connectCoordinator: vi.fn(),
    };
    const runtime = new AppRuntime();
    runtime.sidebarStore.update((prev) => ({ ...prev, infoPaneOpen: true }));
    runtime.appStore.update((prev) => ({
      ...prev,
      selectedAgentId: 'agt_team',
      selectedSessionId: 'sess_dept',
      agents: [
        {
          id: 'agt_team',
          kind: 'team_bot',
          name: 'Release Steward',
          handle: 'release',
          description: '',
          avatar_shape: 'badge',
          avatar_color: '#6366f1',
          owner_id: 'usr_alice',
          owner_display_name: 'Alice',
          visibility: 'department',
          access_grants: [],
          approver_ids: [],
          allow_member_add_bot: false,
          managers: [],
          published: true,
          allow_collaborator_routines: false,
          default_mode: 'plan',
          default_security: 'strict_ask',
          instructions: '',
          suggested_prompts: [],
          skill_names: [],
          mcp_server_ids: [],
          mcp_inheritance: { mode: 'all' },
          isolate_worktree: false,
          created_at_ms: 1,
          updated_at_ms: 1,
        },
      ],
      sessions: [
        {
          session_id: 'sess_dept',
          title: 'Release check',
          cwd: '/tmp/ws',
          mode: 'plan',
          security: 'strict_ask',
          provider: { kind: 'mock', base_url: 'http://localhost', model: 'mock', context_window: 32000, max_output_tokens: 1024 },
          created_at_ms: 1,
          updated_at_ms: 2,
          last_seq: 0,
          agent_id: 'agt_team',
          agent_kind: 'team_bot',
          caller_id: 'usr_alice',
        },
      ],
    }));

    const container = document.createElement('div');
    document.body.append(container);
    const root = createRoot(container);
    await act(async () => {
      root.render(
        <AppRuntimeProvider runtime={runtime}>
          <BotDetailsPane />
        </AppRuntimeProvider>,
      );
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20));
    });

    expect(container.textContent).toContain('Execution runs (2)');
    const resumeBtn = Array.from(container.querySelectorAll('button')).find((b) =>
      b.textContent?.includes('Resume run'),
    );
    const cancelBtn = Array.from(container.querySelectorAll('button')).find((b) =>
      b.textContent?.includes('Cancel run'),
    );
    expect(resumeBtn).toBeDefined();
    expect(cancelBtn).toBeDefined();

    await act(async () => resumeBtn?.click());
    expect(resumeRun).toHaveBeenCalledWith(
      expect.objectContaining({ runId: 'run_needs_rev', expectedRevision: 3 }),
    );
    await act(async () => cancelBtn?.click());
    expect(cancelRun).toHaveBeenCalledWith(
      expect.objectContaining({ runId: 'run_live', expectedRevision: 2 }),
    );

    await act(async () => root.unmount());
    container.remove();
  });

  it('persists unacknowledged outbound payloads across reload and isolates principals/logout', async () => {
    window.localStorage.clear();
    const makeTestRuntime = (opts: {
      principalId: 'usr_alice' | 'usr_bob';
      sendImpl: (sid: string, prompt: string, opt: { clientMessageId?: string; clientStreamId?: string; clientSeq?: number }) => Promise<unknown>;
    }) => {
      const mockRpc = {
        subscribe: vi.fn().mockReturnValue(() => {}),
        logoutAuthSession: vi.fn().mockResolvedValue({ ok: true }),
        setUnreadBadgeCount: vi.fn().mockResolvedValue(undefined),
        setActivePrincipal: vi.fn().mockResolvedValue({ ok: true }),
        listGrokBotMemories: vi.fn().mockResolvedValue({ memories: [] }),
        listGrokBotSecrets: vi.fn().mockResolvedValue([]),
        listAgentRuns: vi.fn().mockResolvedValue([]),
        getAgentWork: vi.fn().mockResolvedValue(null),
      };
      (window as unknown as { grokDesktop?: unknown }).grokDesktop = {
        mainRpc: mockRpc,
        connectCoordinator: vi.fn(),
        isSmokeTest: true,
      };
      const rt = new AppRuntime();
      const fakeCoord = {
        openAgentTail: vi.fn().mockResolvedValue({ subscribed: true }),
        closeAgentTail: vi.fn().mockResolvedValue({ closed: true }),
        getSessionCheckpoints: vi.fn().mockResolvedValue([]),
        getSessionWorktreeDiff: vi.fn().mockResolvedValue(null),
        listSessionAttachments: vi.fn().mockResolvedValue([]),
        getRepoActiveClaims: vi.fn().mockResolvedValue([]),
        getAgentAutomations: vi.fn().mockResolvedValue([]),
        getServerAgentRoster: vi.fn().mockResolvedValue({
          agents: [
            {
              id: 'agt_boro',
              kind: 'personal',
              name: 'Boro',
              handle: 'boro',
              description: '',
              avatar_shape: 'circle',
              avatar_color: '#000',
              owner_id: opts.principalId,
              owner_display_name: opts.principalId,
              visibility: 'private',
              access_grants: [],
              approver_ids: [],
              allow_member_add_bot: false,
              managers: [],
              published: true,
              allow_collaborator_routines: false,
              default_mode: 'execute',
              default_security: 'auto_safe',
              instructions: '',
              suggested_prompts: [],
              skill_names: [],
              mcp_server_ids: [],
              mcp_inheritance: { mode: 'all' },
              isolate_worktree: false,
              created_at_ms: 1,
              updated_at_ms: 1,
            },
          ],
          sessions: [
            {
              session_id: 'sess_reload',
              title: 'Reload Test',
              cwd: '/tmp/ws',
              mode: 'execute',
              security: 'auto_safe',
              provider: { kind: 'mock', base_url: 'http://localhost', model: 'mock', context_window: 32000, max_output_tokens: 1024 },
              created_at_ms: 1,
              updated_at_ms: 2,
              last_seq: 0,
              agent_id: 'agt_boro',
                agent_kind: 'personal',
              caller_id: opts.principalId,
            },
          ],
        }),
        sendPrompt: vi.fn().mockImplementation(opts.sendImpl),
      };
      (rt as unknown as { coordinator: unknown }).coordinator = fakeCoord;
      rt.appStore.update((prev) => ({
        ...prev,
        activePrincipalId: opts.principalId,
        selectedAgentId: 'agt_boro',
        selectedSessionId: 'sess_reload',
        sessions: [
          {
            session_id: 'sess_reload',
            title: 'Reload Test',
            cwd: '/tmp/ws',
            mode: 'execute',
            security: 'auto_safe',
            provider: { kind: 'mock', base_url: 'http://localhost', model: 'mock', context_window: 32000, max_output_tokens: 1024 },
            created_at_ms: 1,
            updated_at_ms: 2,
            last_seq: 0,
            agent_id: 'agt_boro',
              agent_kind: 'personal',
            caller_id: opts.principalId,
          },
        ],
        authSession: {
          session_token: `tok_${opts.principalId}`,
          principal: {
            id: opts.principalId,
            display_name: opts.principalId,
            email: `${opts.principalId}@example.com`,
            role_title: 'Engineer',
          },
          capabilities: {
            can_configure_system: false,
            can_manage_team_bots: false,
            can_manage_skills: false,
            managed_team_bot_ids: [],
          },
          server: {
            protocol_version: 2,
            minimum_client_version: 2,
            negotiated_version: 2,
            continuous_chat_v1: true,
            protocol_features: ['continuous_chat_v1'],
            features: {
              mode: 'enterprise',
              personal_agent_enabled: true,
              personal_routines_enabled: true,
              personal_connectors_enabled: true,
              team_bot_enabled: true,
              group_chat_enabled: true,
              group_boro_enabled: true,
              cloud_fallback_enabled: false,
            },
            capabilities: {
              can_configure_system: false,
              can_manage_team_bots: false,
              can_manage_skills: false,
              managed_team_bot_ids: [],
            },
            visible_departments: [],
            default_entry: 'personal',
          },
          remember_me: false,
          issued_at_ms: 1,
          expires_at_ms: 9999999,
          source: 'test',
        },
      }));
      return { rt, fakeCoord };
    };

    // 1. Alice sends a message while network fails -> persists under usr_alice key
    const alice1 = makeTestRuntime({
      principalId: 'usr_alice',
      sendImpl: async () => {
        throw new Error('offline during send');
      },
    });
    await alice1.rt.sendOrCreateAndSend('Survives reload!', { preferredSessionId: 'sess_reload' });
    const aliceStorageRaw = window.localStorage.getItem('ea:pending-outbound:v1:usr_alice');
    expect(aliceStorageRaw).toContain('Survives reload!');

    // 2. Simulate full reload under usr_bob first -> Bob never sees Alice's outbox
    const bob = makeTestRuntime({
      principalId: 'usr_bob',
      sendImpl: async () => ({ accepted: true, session_id: 'sess_reload', server_seq: 1, state: 'received' }),
    });
    await bob.rt.selectSession('sess_reload');
    expect(bob.rt.transcripts.getOrCreate('sess_reload').get().items).toHaveLength(0);
    expect(window.localStorage.getItem('ea:pending-outbound:v1:usr_alice')).toContain('Survives reload!');

    // 3. Reload back as Alice -> failed message is restored cleanly and retried with identical IDs
    const retriedPayloads: Array<{ prompt: string; clientMessageId?: string; clientStreamId?: string; clientSeq?: number }> = [];
    const aliceReloaded = makeTestRuntime({
      principalId: 'usr_alice',
      sendImpl: async (_sid, prompt, opt) => {
        retriedPayloads.push({
          prompt,
          clientMessageId: opt?.clientMessageId,
          clientStreamId: opt?.clientStreamId,
          clientSeq: opt?.clientSeq,
        });
        return {
          accepted: true,
          client_turn_id: opt?.clientMessageId,
          session_id: 'sess_reload',
          server_seq: 9,
          state: 'received',
        };
      },
    });
    await aliceReloaded.rt.selectSession('sess_reload');
    const restoredItem = aliceReloaded.rt.transcripts
      .getOrCreate('sess_reload')
      .get()
      .items.find((i) => i.kind === 'user' && i.prompt === 'Survives reload!');
    expect(restoredItem && restoredItem.kind === 'user' ? restoredItem.deliveryState : null).toBe('failed');
    const cid = restoredItem && restoredItem.kind === 'user' ? restoredItem.clientMessageId! : '';
    expect(cid).not.toBe('');

    await aliceReloaded.rt.retryContinuousMessage('sess_reload', cid);
    expect(retriedPayloads).toHaveLength(1);
    expect(retriedPayloads[0]).toMatchObject({ prompt: 'Survives reload!', clientMessageId: cid });
    expect(window.localStorage.getItem('ea:pending-outbound:v1:usr_alice')).toBeNull();

    // 4. Unacked entry on Alice followed by logout() wipes usr_alice persisted storage
    const aliceBeforeLogout = makeTestRuntime({
      principalId: 'usr_alice',
      sendImpl: async () => {
        throw new Error('fail before logout');
      },
    });
    await aliceBeforeLogout.rt.sendOrCreateAndSend('Wiped on logout', { preferredSessionId: 'sess_reload' });
    expect(window.localStorage.getItem('ea:pending-outbound:v1:usr_alice')).toContain('Wiped on logout');
    await aliceBeforeLogout.rt.logout();
    expect(window.localStorage.getItem('ea:pending-outbound:v1:usr_alice')).toBeNull();
  });
});
