/* @layer renderer-app @kind logic */
import { useMemo } from 'react';
import { checkRunsOf, useCheckRuns } from '../../../../../data/remote';
import type { PullRequestDoc } from '../changes.type';
import { failingPrIds } from '../model/failing-prs';

const usePrFailing = (boardKey: string, prs: readonly PullRequestDoc[]): ReadonlySet<string> => {
  const runs = useCheckRuns(boardKey);
  return useMemo(() => {
    const ids = prs.filter((pr) => pr.status === 'open').map((pr) => pr.id);
    return failingPrIds(ids, ids.map((pr) => (runs ? checkRunsOf(runs, boardKey, { pr }) : null)));
  }, [runs, prs, boardKey]);
};

export { usePrFailing };
