/* @layer renderer-app @kind logic */
import { moveCard } from '@drizztdourden08/tessera';
import type { KanbanColumn } from '@drizztdourden08/tessera';
import type { PlaceAmong } from '../../../../../data/kanban';
import { placeAmong } from './place-among';
import type { CardData, DropInput, DropPlan } from './model.type';
import { isNatural } from './is-natural';
import { peerCards } from './peer-cards';

const reversed = (input: DropInput): boolean => !isNatural(input.order, input.direction);

const peersIn = (columns: readonly KanbanColumn<CardData>[], columnId: string, cardId: string): CardData[] =>
  peerCards(columns.find((column) => column.id === columnId)?.cards ?? [], cardId);

const idsOf = (cards: readonly CardData[]): string => cards.map((card) => card.id).join(' ');

const withinColumn = (input: DropInput, landed: readonly CardData[]): DropPlan => {
  const { move } = input;
  const before = peersIn(input.columns, move.from.columnId, move.cardId);
  if (idsOf(before) === idsOf(landed)) return { kind: 'none' };
  if (input.order === 'rank') {
    const place = placeAmong(landed, move.cardId, reversed(input));
    return place ? { kind: 'reorder', place } : { kind: 'none' };
  }
  const place = placeAmong(landed, move.cardId);
  return place ? { kind: 'reorder', place, switchOrder: true } : { kind: 'none' };
};

const targetOf = (input: DropInput): string => (input.group === 'status' ? input.targets?.get(input.move.to.columnId) : undefined) ?? input.move.to.columnId;

const acrossColumns = (input: DropInput, landed: readonly CardData[]): DropPlan => {
  const { group } = input;
  if (group !== 'status' && group !== 'thread') return { kind: 'group-off' };
  const place: PlaceAmong | null = input.order === 'rank' ? placeAmong(landed, input.move.cardId, reversed(input)) : null;
  return { kind: group, to: targetOf(input), place: place ?? {} };
};

const planDrop = (input: DropInput): DropPlan => {
  const { columns, move } = input;
  const landed = peersIn(moveCard(columns, move), move.to.columnId, move.cardId);
  return move.from.columnId === move.to.columnId ? withinColumn(input, landed) : acrossColumns(input, landed);
};

export { planDrop };
