import { expect, it } from 'vitest';
import { createEmptyTranscriptState, reduceSessionEvent } from '../transcript-store/index.js';
import type { EventMsg } from '../../shared/ea-types.js';

it('keeps one active turn through planning and handoff, ignoring stale updates', () => {
  let state = createEmptyTranscriptState('s');
  const send = (seq: number, msg: EventMsg) => {
    state = reduceSessionEvent(state, { session_id: 's', seq, timestamp_ms: 1234, msg });
  };
  send(1, {type:'turn_started',turn_id:'t',user_prompt:'start',mode:'execute'});
  const start = {type:'subagent_update',subagent_id:'t',role:'context_planner',status:'running'} as const;
  send(2,start);
  expect(state.organizingSince).toBe(1234);
  send(3,{...start,status:'finished'});
  send(2,start);
  send(4,{...start,subagent_id:'another'});
  expect(state.organizingSince).toBeUndefined();
  send(5,{...start,role:'task_segment',status:'3'});
  expect(state.segment).toBe(3);
  expect(state.turnActive).toBe(true);
  const usage={prompt_tokens:5,completion_tokens:2,cached_tokens:0,estimated_context_pct:42,effective_window:16384};
  send(6,{type:'turn_completed',turn_id:'t',usage,status:'completed'});
  send(7,start);
  expect(state.latestUsage).toEqual(usage);
  expect(state.organizingSince).toBeUndefined();
  expect(state.turnActive).toBe(false);
});
