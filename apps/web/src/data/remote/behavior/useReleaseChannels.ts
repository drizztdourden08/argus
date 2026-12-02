/* @layer renderer-app @kind logic */
import { useMemo } from 'react';
import type { ReleaseChannel } from '../remote.type';
import { NO_CHANNELS } from './use-release-channels.constants';
import { useProjectReleases } from './useProjectReleases';

const useReleaseChannels = (project: string): ReleaseChannel[] | null => {
  const all = useProjectReleases();
  return useMemo(() => (all ? (all.find((entry) => entry.project === project)?.channels ?? NO_CHANNELS) : null), [all, project]);
};

export { useReleaseChannels };
