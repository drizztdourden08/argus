/* @layer renderer-app @kind logic */
import { useCheckRuns } from '../../../../data/remote';
import type { CheckRun } from '../../../../data/remote';

const useChangeChecks = (boardKey: string, pr: string): CheckRun[] | null => useCheckRuns(boardKey, { pr });

export { useChangeChecks };
