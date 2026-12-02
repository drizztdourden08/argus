/* @layer renderer-app @kind logic */
import { PORTFOLIO_SCOPE, useOptionalDoc } from '../../../data/react';
import type { OverlordStatus } from '../../../data/overlord';

const useOverlordStatus = (): OverlordStatus | null => useOptionalDoc<OverlordStatus>(PORTFOLIO_SCOPE, 'overlord', 'status');

export { useOverlordStatus };
