/* @layer renderer-app @kind logic */
import type { KanbanCardData } from '@drizztdourden08/tessera';
import type { PlaceAmong } from '../../../../../data/kanban';

const placeAmong = (cards: readonly KanbanCardData[], id: string, reversed = false): PlaceAmong | null => {
  const index = cards.findIndex((card) => card.id === id);
  if (index < 0) return null;
  const next = cards[index + 1];
  const previous = cards[index - 1];
  if (next) return reversed ? { after: next.id } : { before: next.id };
  if (previous) return reversed ? { before: previous.id } : { after: previous.id };
  return null;
};

export { placeAmong };
