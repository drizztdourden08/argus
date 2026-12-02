/* @layer renderer-app @kind component */
import { Box, EmptyState, Flex, Text } from '@drizztdourden08/tessera';
import type { Item } from '../../../../data/kanban';
import { useCollection } from '../../../../data/react';
import { useReleaseChannels } from '../../../../data/remote';
import type { PullRequest } from '../../../../data/types';
import { ChannelList } from '../../../releases';
import { useTabView } from '../../BoardTabsRow';
import { TabPanel, useTabLayout } from '../../shared';
import { releaseStats } from './model/release-stats';
import { viewChannels } from './model/releases-view';
import { EMPTY_HINT, EMPTY_TEXT, LAYOUT_IDS, LOADING_TEXT, NO_MATCH_TEXT, RELEASES_SETUP, RELEASES_TAB } from './releases.constants';
import type { ReleasesTabProps } from './releases.type';
import { ReleasesTools } from './ReleasesTools';

const ReleasesTab = (props: ReleasesTabProps) => {
  const { boardKey } = props;
  const data = useReleaseChannels(boardKey);
  const items = useCollection<Item>(boardKey, 'items');
  const prs = useCollection<PullRequest>(boardKey, 'prs');
  const [layout, setLayout] = useTabLayout(RELEASES_TAB, boardKey, LAYOUT_IDS, 'normal');
  const view = useTabView(RELEASES_TAB, RELEASES_SETUP);
  if (!data) return <Text tone="muted">{LOADING_TEXT}</Text>;
  const shown = viewChannels(data, view.filters, view.order, view.direction);
  return (
    <>
      <ReleasesTools boardKey={boardKey} view={view} channels={data} layout={{ value: layout, onChange: setLayout }} />
      <TabPanel label="Releases" stats={releaseStats(data)}>
        {shown.length > 0 && (
          <Flex direction="column" gap="lg">
            {shown.map((channel) => (
              <Box key={channel.channel} data-swap-item>
                <ChannelList channels={[channel]} project={boardKey} prefixed={false} layout={layout} shipped={{ items: items.docs, prs: prs.docs }} />
              </Box>
            ))}
          </Flex>
        )}
        {shown.length === 0 && <EmptyState message={data.length > 0 ? NO_MATCH_TEXT : EMPTY_TEXT} hint={data.length > 0 ? undefined : EMPTY_HINT} />}
      </TabPanel>
    </>
  );
};

export { ReleasesTab };
