/* @layer renderer-app @kind logic */
import { useMemo } from 'react';
import { useOverlordTranscript } from '../../../data/overlord';
import type { OverlordFeedApi } from '../OverlordChat.type';
import { useOverlordStatus } from './useOverlordStatus';

const useOverlordFeedState = (): OverlordFeedApi => {
  const status = useOverlordStatus();
  const feed = useOverlordTranscript(status?.sessionId ?? null);
  return useMemo(() => ({ status, lines: feed.lines, problem: feed.problem }), [status, feed.lines, feed.problem]);
};

export { useOverlordFeedState };
