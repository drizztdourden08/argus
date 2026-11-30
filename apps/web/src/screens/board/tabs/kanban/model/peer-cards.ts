/* @layer renderer-app @kind logic */
import { epicKeyOf } from './epic-key';
import { NO_EPIC_ID } from './epic.constants';
import type { CardData } from './model.type';

const laneOf = (group: string | undefined): string => {
  const key = group ? epicKeyOf(group) : null;
  return key ? (key.epic ?? NO_EPIC_ID) : (group ?? '');
};

const peerCards = (cards: readonly CardData[], id: string): CardData[] => {
  const card = cards.find((candidate) => candidate.id === id);
  if (!card) return [];
  const ids = new Set(cards.map((candidate) => candidate.id));
  const parentOf = (other: CardData): string => (other.item.parent && ids.has(other.item.parent) ? other.item.parent : '');
  const lane = laneOf(card.group);
  const parent = parentOf(card);
  return cards.filter((other) => laneOf(other.group) === lane && parentOf(other) === parent);
};

export { peerCards };
