/* @layer renderer-app @kind logic */
import { useMemo } from 'react';
import { PORTFOLIO_SCOPE, useCollection } from '../../react';
import { checkRunsOf } from '../check-runs-of';
import type { CheckQuery, CheckRun } from '../remote.type';

const useCheckRuns = (project: string, query: CheckQuery = {}): CheckRun[] | null => {
  const { ready, docs } = useCollection<CheckRun>(PORTFOLIO_SCOPE, 'checks');
  const { commit, pr } = query;
  return useMemo(() => (ready ? checkRunsOf(docs, project, { commit, pr }) : null), [ready, docs, project, commit, pr]);
};

export { useCheckRuns };
