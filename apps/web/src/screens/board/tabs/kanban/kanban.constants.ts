/* @layer renderer-app @kind constants */
import type { KanbanBoardProps, TagCategoryColor, TagUrgencyColor, TesseraOverrides } from '@drizztdourden08/tessera';
import type { NoteKind } from '../../owner-posts';
import type { PurgeDraft, PurgeScope } from './trash';

const EPIC_ACCENT: TagCategoryColor = 'violet';

const NOW_TICK_MS = 60_000;

const BOARD_LABEL = 'Work items';

const BOARD_LAYOUT = {
  label: BOARD_LABEL,
  columnWidth: 'fill',
  columnHeight: 'fit',
  foldable: false,
  stack: true,
  cardFrame: 'none',
  grip: false,
  cardDrag: true,
} as const satisfies Partial<KanbanBoardProps>;

const EMPTY_COLUMN_STRINGS: TesseraOverrides = { strings: { kanbanBoard: { empty: 'none' } } };

const STATUS_TONES: Record<string, TagUrgencyColor> = {
  todo: 'info',
  doing: 'success',
  review: 'warning',
  pending: 'warning',
  manual: 'warning',
  partial: 'warning',
  pass: 'success',
  fail: 'danger',
  blocked: 'danger',
};

const AGENT_TONES: Record<string, TagUrgencyColor> = {
  working: 'success',
  running: 'success',
  idle: 'info',
  waiting: 'warning',
  blocked: 'warning',
  stalled: 'warning',
  failed: 'danger',
  lost: 'danger',
};

const DEP_HEADINGS = { waits: 'Waiting on', asked: 'Requested by' } as const;

const NEEDS_YOU_TIP = 'A question, a to-do or a test waits on you.';

const NO_ITEMS_TEXT = 'No work item yet. Threads enter their own as they take work on.';

const TYPING_SELECTOR = 'input, textarea, select, [contenteditable]';

const COMPOSE_KINDS: { value: NoteKind; label: string }[] = [
  { value: 'decision', label: 'Decision' },
  { value: 'followup', label: 'Note' },
];

const PURGE_SENT = 'Purge sent. The counts are checked, a backup is written, then the records are removed.';

const DEFAULT_PURGE: PurgeDraft = { scope: 'thread', thread: '', keep: [], status: [], idle: 30, confirm: '' };

const PURGE_SCOPES: { value: PurgeScope; label: string }[] = [
  { value: 'thread', label: 'This thread' },
  { value: 'keep', label: 'Every thread except the checked ones' },
  { value: 'status', label: 'By thread status' },
  { value: 'idle', label: 'Threads idle for more than' },
  { value: 'trash', label: 'Empty the trash (every deleted record)' },
];

const NOTE_WORD: Record<NoteKind, string> = { decision: 'decision', followup: 'note' };

const ORDER_HINT = 'The order is now Manual, so the card stays where you dropped it.';

const GROUP_HINT = 'Group by Status or Thread to move a card across columns.';

const DONE_TIP = 'The done and dropped items are hidden until you open them. A status filter on Done or Dropped shows them too.';

const PARENT_HINT = 'Every ticket needs an epic. Pick one.';

export { AGENT_TONES, BOARD_LAYOUT, DEP_HEADINGS, DONE_TIP, EPIC_ACCENT, EMPTY_COLUMN_STRINGS, GROUP_HINT, NOTE_WORD, DEFAULT_PURGE, PURGE_SCOPES, PURGE_SENT, STATUS_TONES, COMPOSE_KINDS, ORDER_HINT, NEEDS_YOU_TIP, NO_ITEMS_TEXT, NOW_TICK_MS, PARENT_HINT, TYPING_SELECTOR };
