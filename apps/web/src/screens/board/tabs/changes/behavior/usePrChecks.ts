/* @layer renderer-app @kind logic */
import { useCheckRuns } from '../../../../../data/remote';
import type { CheckRun } from '../../../../../data/remote';
import type { PullRequestDoc } from '../changes.type';

const usePrChecks = (boardKey: string, pr: PullRequestDoc): CheckRun[] | null => useCheckRuns(boardKey, { pr: pr.id });

export { usePrChecks };
