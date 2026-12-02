/* @layer renderer-app @kind test */
import { render, screen, within } from '@testing-library/react';
import { MemoryRouter } from 'react-router';
import { describe, expect, it } from 'vitest';
import { DataProvider } from '../../src/data/react';
import { createScopeStreams } from '../../src/data/stream';
import { ReleasesTab } from '../../src/screens/board/tabs/releases';
import { cleanAfterEach } from '../board-tests/board-dom';
import { createFakeSources } from '../helpers/fake-source';
import { renderAt } from '../helpers/render-at';
import { ago, MIN, replay, versionDoc } from './helpers/fixtures';
import { stubRemote } from './helpers/stub-remote';
import { feed } from '../overview/helpers/feed';

cleanAfterEach();

const CHANNELS = [
  {
    channel: 'stable',
    latest: '1.2.0',
    versions: [
      versionDoc('1.1.0', { publishedAt: ago(60 * MIN), replay: replay('done', 'https://github.com/o/r/releases/tag/v1.1.0') }),
      versionDoc('1.2.0', { publishedAt: ago(5 * MIN) }),
    ],
  },
  { channel: 'beta', latest: '1.3.0-beta.1', versions: [versionDoc('1.3.0-beta.1', { notesUrl: null, assets: [], packages: [] })] },
];

const mountBoard = async (releases: Record<string, object>) => {
  stubRemote({});
  const fake = createFakeSources();
  const view = render(
    <DataProvider streams={createScopeStreams(fake.open)}>
      <MemoryRouter>
        <ReleasesTab boardKey="rotp" />
      </MemoryRouter>
    </DataProvider>,
  );
  await feed(fake.sources, { releases });
  return view;
};

describe('S1 the board Releases tab', { tags: ['standard'] }, () => {
  it('shows the channels and marks the latest version', async () => {
    await mountBoard({ rotp: { project: 'rotp', channels: CHANNELS } });
    expect(await screen.findByRole('list', { name: 'Channel stable' })).toBeTruthy();
    expect(screen.getByText('latest 1.2.0')).toBeTruthy();
    const newest = within(screen.getByRole('group', { name: 'Release 1.2.0 of channel stable' }));
    expect(newest.queryByText('latest')).toBeNull();
    const older = within(screen.getByRole('group', { name: 'Release 1.1.0 of channel stable' }));
    expect(older.queryByText('latest')).toBeNull();
  });

  it('shows the title, tag, short commit, age, notes link and replay state of a version', async () => {
    await mountBoard({ rotp: { project: 'rotp', channels: CHANNELS } });
    const card = within(await screen.findByRole('group', { name: 'Release 1.2.0 of channel stable' }));
    expect(card.getByText('Release 1.2.0')).toBeTruthy();
    expect(card.queryByText('v1.2.0')).toBeNull();
    expect(card.getByText('0123456')).toBeTruthy();
    expect(card.getByText('5m')).toBeTruthy();
    expect(card.getByRole('link', { name: 'Release notes' }).getAttribute('href')).toBe('/releases/rotp/stable/1.2.0/notes.md');
    expect(card.getByText('waits for the go')).toBeTruthy();
    const done = within(screen.getByRole('group', { name: 'Release 1.1.0 of channel stable' }));
    expect(done.getByRole('link', { name: 'on GitHub' }).getAttribute('href')).toBe('https://github.com/o/r/releases/tag/v1.1.0');
  });

  it('counts the files and packages of a version on its card and leaves the lists to the Files tab', async () => {
    await mountBoard({ rotp: { project: 'rotp', channels: CHANNELS } });
    const card = within(await screen.findByRole('group', { name: 'Release 1.2.0 of channel stable' }));
    expect(card.getByText('1 package')).toBeTruthy();
    expect(card.getByText('1 file')).toBeTruthy();
    expect(card.queryByRole('link', { name: 'rotp-1.2.0-setup.exe' })).toBeNull();
    expect(card.getByRole('button', { name: /^Open V-1\.2\.0/ })).toBeTruthy();
  });

  it('shows compact stats in the header and no panel title', async () => {
    await mountBoard({ rotp: { project: 'rotp', channels: CHANNELS } });
    await screen.findByRole('list', { name: 'Channel stable' });
    expect(screen.queryByRole('heading', { name: 'Releases' })).toBeNull();
    expect(screen.getByText('wait for the go')).toBeTruthy();
  });

  it('says the releases are loading until their docs arrive', async () => {
    stubRemote({});
    const fake = createFakeSources();
    render(
      <DataProvider streams={createScopeStreams(fake.open)}>
        <MemoryRouter>
          <ReleasesTab boardKey="rotp" />
        </MemoryRouter>
      </DataProvider>,
    );
    expect(await screen.findByText('Loading the releases.')).toBeTruthy();
  });
});

describe('S1 the overview Releases tab', { tags: ['standard'] }, () => {
  it('groups the releases by project', async () => {
    stubRemote({});
    const { sources } = renderAt('/#releases');
    await feed(sources, {
      releases: {
        rotp: { project: 'rotp', channels: CHANNELS },
        brock: { project: 'brock', channels: [{ channel: 'stable', latest: '0.9.0', versions: [versionDoc('0.9.0')] }] },
        empty: { project: 'empty', channels: [] },
      },
    });
    expect(await screen.findByRole('link', { name: 'rotp' })).toBeTruthy();
    expect(screen.getByRole('link', { name: 'brock' })).toBeTruthy();
    expect(screen.queryByRole('link', { name: 'empty' })).toBeNull();
    expect(screen.getByRole('group', { name: 'Release 0.9.0 of channel stable' })).toBeTruthy();
    expect(screen.getByRole('group', { name: 'Release 1.2.0 of channel stable' })).toBeTruthy();
  });
});
