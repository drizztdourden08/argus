/* @layer renderer-app @kind logic */
import { toast } from '@drizztdourden08/tessera';
import type { ItemRef } from '../../../../../data/kanban';
import type { DropPlan } from '../model';
import { GROUP_HINT, ORDER_HINT } from '../kanban.constants';
import type { ItemOps } from '../kanban.type';

const applyDrop = (plan: DropPlan, item: ItemRef, ops: ItemOps, toManual: () => void): void => {
  const { id } = item;
  switch (plan.kind) {
    case 'none':
      return;
    case 'group-off':
      toast({ message: GROUP_HINT, variant: 'info' });
      return;
    case 'reorder':
      if (plan.switchOrder) {
        toManual();
        toast({ message: ORDER_HINT, variant: 'info' });
      }
      void ops.move(item, plan.place, `Reordered ${id}.`);
      return;
    case 'status':
      void ops.move(item, { ...plan.place, status: plan.to }, `Moved ${id} to ${plan.to}.`);
      return;
    case 'thread':
      void ops.move(item, { ...plan.place, thread: plan.to }, `Reassigned ${id} to ${plan.to}.`);
  }
};

export { applyDrop };
