/* @layer renderer-app @kind logic */
import { PORTFOLIO_SCOPE, useOptionalDoc } from '../../../data/react';
import type { OverlordApproval } from '../../../data/overlord';
import { NONE } from './overlord-approvals.constants';

const useOverlordApprovals = (): OverlordApproval[] => useOptionalDoc<{ approvals: OverlordApproval[] }>(PORTFOLIO_SCOPE, 'overlord', 'approvals')?.approvals ?? NONE;

export { useOverlordApprovals };
