/* @layer renderer-app @kind constants */
import type { SegmentOption } from '@drizztdourden08/tessera';
import type { NextRunPhase } from '../../../data/types';
import type { Direction, SlotPair } from './next.type';

const ACCOUNTS_STATUS_COLL = 'accountsStatus';
const STATUS_DOC = 'status';
const NEXT_PATH = '/api/accounts/next';
const NEXT_SAVED = 'Next switch saved.';
const NEXT_CLEARED = 'Next switch cleared.';

const TAB_SWITCH = 'switch';
const TAB_SYNC = 'sync';
const ACCOUNT_TABS = [
  { id: TAB_SWITCH, label: 'Switch' },
  { id: TAB_SYNC, label: 'Manual sync' },
];

const DRAG_TYPE = 'application/x-argus-account';
const SLOT_CLEAR = 'Clear';
const SLOT_PICKED = 'Your pick';
const SLOT_AUTO = 'Auto';
const EMPTY_PAIR: SlotPair = { left: null, right: null };
const CARDS_LABEL = 'Accounts';
const SLOT_FROM = 'From';
const SLOT_TO = 'To';
const SLOT_LEFT = 'Left account';
const SLOT_RIGHT = 'Right account';
const STRIP_LABEL = 'Next switch';
const WHEN_UNKNOWN = 'When is not known yet';
const PANE_LABEL = 'Account details';

const STEP_ASKED = 'handover-asked';
const STEP_DONE = 'handover-done';
const STEP_SWITCHED = 'switched';
const STEP_LABELS = { asked: 'Handover asked', done: 'Handover done', limit: 'Limit confirmed', switched: 'Switched' } as const;
const STEP_OF_PHASE: Readonly<Record<NextRunPhase, string | null>> = {
  idle: null,
  'handover-asked': STEP_ASKED,
  'handover-done': STEP_DONE,
  'limit-confirmed': STEP_DONE,
  switching: STEP_SWITCHED,
  switched: STEP_SWITCHED,
  failed: null,
};

const DIRECTION_LTR = 'ltr';
const DIRECTION_RTL = 'rtl';
const DIRECTION_BOTH = 'both';
const DIRECTION_LABEL = 'Direction';
const DIRECTION_TEXT: Readonly<Record<Direction, string>> = {
  ltr: 'Left onto right',
  rtl: 'Right onto left',
  both: 'Both ways, chosen by hand in the diff',
};
const DIRECTION_OPTIONS: SegmentOption<Direction>[] = [
  { value: DIRECTION_RTL, icon: 'arrow-left', hint: { label: 'Right to left', description: 'Copy the right account onto the left one.' } },
  { value: DIRECTION_BOTH, icon: 'arrow-left-right', hint: { label: 'Both ways', description: 'Open the diff and choose each side by hand.' } },
  { value: DIRECTION_LTR, icon: 'arrow-right', hint: { label: 'Left to right', description: 'Copy the left account onto the right one.' } },
];
const SYNC_PAIR_LABEL = 'Accounts to sync';
const SYNC_GO_COPY = 'Copy';
const SYNC_GO_REVIEW = 'Review both';
const FINISHED_PHASES = new Set<NextRunPhase>(['switched', 'failed']);

export {
  ACCOUNT_TABS, ACCOUNTS_STATUS_COLL, CARDS_LABEL, DIRECTION_BOTH, DIRECTION_LABEL, DIRECTION_LTR, DIRECTION_OPTIONS, DIRECTION_TEXT, DRAG_TYPE,
  EMPTY_PAIR, FINISHED_PHASES, NEXT_CLEARED, NEXT_PATH, NEXT_SAVED, PANE_LABEL, SLOT_AUTO, SLOT_CLEAR, SLOT_FROM, SLOT_LEFT, SLOT_PICKED,
  SLOT_RIGHT, SLOT_TO, STEP_ASKED, STEP_DONE, STEP_LABELS, STEP_OF_PHASE, STEP_SWITCHED, STATUS_DOC, STRIP_LABEL, SYNC_GO_COPY, SYNC_GO_REVIEW,
  SYNC_PAIR_LABEL, TAB_SWITCH, TAB_SYNC, WHEN_UNKNOWN,
};
