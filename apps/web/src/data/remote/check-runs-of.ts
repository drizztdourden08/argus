/* @layer renderer-app @kind logic */
import type { CheckQuery, CheckRun } from './remote.type';
import { MIN_SHORT } from './check-runs-of.constants';

const numberOf = (run: CheckRun): number => Number(run.id.replace('C-', ''));

const sameCommit = (have: string, asked: string): boolean => {
  const [a, b] = [have.toLowerCase(), asked.toLowerCase()];
  return a === b || (Math.min(a.length, b.length) >= MIN_SHORT && (a.startsWith(b) || b.startsWith(a)));
};

const matches = (run: CheckRun, project: string, query: CheckQuery): boolean =>
  run.project === project
  && (query.commit === undefined || sameCommit(run.commit, query.commit))
  && (query.pr === undefined || (run.pr ?? '').toLowerCase() === query.pr.toLowerCase());

const checkRunsOf = (docs: readonly CheckRun[], project: string, query: CheckQuery = {}): CheckRun[] =>
  docs.filter((run) => matches(run, project, query)).sort((a, b) => numberOf(b) - numberOf(a));

export { checkRunsOf };
