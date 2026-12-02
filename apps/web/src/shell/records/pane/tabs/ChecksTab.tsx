/* @layer renderer-app @kind component */
import { Text } from '@drizztdourden08/tessera';
import { CHECKS_NONE, CHECKS_READING } from '../../../../screens/board/tabs/changes';
import { EmptyLine } from '../../../../screens/board/tabs/kanban/sub-components/EmptyLine';
import { CheckRows } from '../checks/CheckRows';
import { useChangeChecks } from '../checks/useChangeChecks';
import type { RecordBodyProps } from '../pane.type';

const ChecksTab = (props: RecordBodyProps) => {
  const { data } = props;
  const checks = useChangeChecks(data.boardKey, data.target.id);
  if (!checks) return <Text tone="muted">{CHECKS_READING}</Text>;
  if (checks.length === 0) return <EmptyLine>{CHECKS_NONE}</EmptyLine>;
  return <CheckRows data={data} runs={checks} />;
};

export { ChecksTab };
