/* @layer renderer-app @kind logic */
import { useMemo } from 'react';
import { PORTFOLIO_SCOPE, useCollection } from '../../react';
import type { ProjectReleases } from '../remote.type';

const useProjectReleases = (): ProjectReleases[] | null => {
  const { ready, docs } = useCollection<ProjectReleases>(PORTFOLIO_SCOPE, 'releases');
  return useMemo(() => (ready ? docs : null), [ready, docs]);
};

export { useProjectReleases };
