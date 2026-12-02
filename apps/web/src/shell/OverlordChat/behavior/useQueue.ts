/* @layer renderer-app @kind logic */
import { useAction } from '../../../data/overlord';
import type { OverlordQueue } from '../../../data/overlord';
import { PORTFOLIO_SCOPE, useOptionalDoc } from '../../../data/react';

const useQueue = () => {
  const queue = useOptionalDoc<OverlordQueue>(PORTFOLIO_SCOPE, 'overlord', 'queue');
  const action = useAction();
  return { queue, action };
};

export { useQueue };
