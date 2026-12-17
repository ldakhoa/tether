import { useCallback, useEffect, useSyncExternalStore, type Dispatch, type SetStateAction } from 'react';
import { hubReachable, isNoAnswerMessage, onHubRecovered } from './hubLink.ts';

/** Whether the hub is answering. False from the first request it did not answer until one is. */
export function useHubReachable(): boolean {
  return useSyncExternalStore(hubReachable.subscribe, hubReachable.getSnapshot);
}

/** Runs `recovered` when the hub answers again after it had not. */
export function useHubRecovered(recovered: () => void): void {
  useEffect(() => onHubRecovered(recovered), [recovered]);
}

/** What a button that needs the hub says, when the hub is not answering. */
export const HUB_DOWN_HINT = 'The hub is not answering right now.';

/**
 * Clears a failure the page is showing once the hub is back, when it is the hub's silence that
 * failed it. `again` runs after, for a read that can be tried again by itself (never an action).
 */
export function useNoAnswerCleared(shown: string, set: Dispatch<SetStateAction<string>>, again?: () => void): void {
  useHubRecovered(useCallback(() => {
    if (!isNoAnswerMessage(shown)) return;
    set('');
    again?.();
  }, [shown, set, again]));
}
