/* @layer renderer-app @kind logic */
import { useMemo } from 'react';
import { useSearchParams } from 'react-router';
import {
  SPEND_POLL_MS,
  controlOverlord, decideApproval, readSpend, switchMode, useAction,
} from '../../../data/overlord';
import type { ApprovalDecision, OverlordAction, OverlordMode } from '../../../data/overlord';
import { useRemoteRead } from '../../../data/remote';
import { APPROVAL_PARAM } from '../OverlordChat.constants';
import { pendingApprovals } from './pending-approvals';
import { useOverlordApprovals } from './useOverlordApprovals';
import { useOverlordStatus } from './useOverlordStatus';

const useOverlordPanel = () => {
  const [params] = useSearchParams();
  const status = useOverlordStatus();
  const spend = useRemoteRead(readSpend, SPEND_POLL_MS);
  const approvals = useOverlordApprovals();
  const control = useAction();
  const decision = useAction();
  const modeAction = useAction();
  const pending = useMemo(() => pendingApprovals(approvals, params.get(APPROVAL_PARAM)), [approvals, params]);

  return {
    status,
    spend: spend.data,
    pending,
    control,
    decision,
    modeAction,
    onControl: (action: OverlordAction) => void control.run(() => controlOverlord(action)),
    onDecide: (id: string, choice: ApprovalDecision) => void decision.run(() => decideApproval(id, choice)),
    onSwitch: (mode: OverlordMode) => void modeAction.run(() => switchMode(mode)),
  };
};

export { useOverlordPanel };
