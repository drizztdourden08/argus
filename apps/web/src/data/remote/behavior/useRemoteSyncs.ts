/* @layer renderer-app @kind logic */
import { PORTFOLIO_SCOPE, useOptionalDoc } from '../../react';
import type { RemoteInfo, SyncMap } from '../remote.type';
import { NO_SYNCS } from './use-remote-syncs.constants';

const useRemoteSyncs = (): SyncMap | null => {
  const info = useOptionalDoc<RemoteInfo>(PORTFOLIO_SCOPE, 'remote', 'info');
  return info ? (info.syncs ?? NO_SYNCS) : null;
};

export { useRemoteSyncs };
