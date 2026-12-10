// The places the Location pop-up offers, the Mac's, and what it shows as chosen.

export interface Place {
  latitude: number;
  longitude: number;
}

export interface LocationPreset extends Place {
  name: string;
}

export const LOCATION_PRESETS: readonly LocationPreset[] = [
  { name: 'Cupertino', latitude: 37.3349, longitude: -122.009 },
  { name: 'New York', latitude: 40.758, longitude: -73.9855 },
  { name: 'London', latitude: 51.5072, longitude: -0.1276 },
  { name: 'Paris', latitude: 48.8584, longitude: 2.2945 },
  { name: 'Tokyo', latitude: 35.6812, longitude: 139.7671 },
  { name: 'Sydney', latitude: -33.8568, longitude: 151.2153 },
  { name: 'São Paulo', latitude: -23.5505, longitude: -46.6333 },
  { name: 'Cape Town', latitude: -33.9249, longitude: 18.4241 },
];

/** The pop-up's values that are not a preset's name. */
export const NO_LOCATION = 'none';
export const CUSTOM_LOCATION = 'custom';
export const ROUTE_LOCATION = 'route';

export function presetAt(place: Place | null | undefined): LocationPreset | undefined {
  if (!place) return undefined;
  return LOCATION_PRESETS.find((preset) =>
    preset.latitude === place.latitude && preset.longitude === place.longitude);
}

/** What the pop-up has selected for the simulated place and the route the page started. */
export function locationChoice(place: Place | null | undefined, routeName: string | null): string {
  if (routeName !== null) return ROUTE_LOCATION;
  if (!place) return NO_LOCATION;
  return presetAt(place)?.name ?? CUSTOM_LOCATION;
}

/** The pop-up's sections: None, the places, then a place of one's own and a route. */
export function locationGroups(choice: string, routeName: string | null, can: {
  set: boolean; clear: boolean; play: boolean;
}) {
  const last = [];
  if (can.set) last.push({ value: CUSTOM_LOCATION, label: choice === CUSTOM_LOCATION ? 'Custom' : 'Custom Location…' });
  if (can.play) last.push({ value: ROUTE_LOCATION, label: routeName ?? 'GPX Route…' });
  return [
    { label: '', options: can.clear ? [{ value: NO_LOCATION, label: 'None' }] : [] },
    { label: '', options: can.set ? LOCATION_PRESETS.map(({ name }) => ({ value: name, label: name })) : [] },
    { label: '', options: last },
  ].filter((group) => group.options.length > 0);
}

/** The card's summary, in the Mac's words. */
export function locationSummary(place: Place | null | undefined, routeName: string | null): string {
  const choice = locationChoice(place, routeName);
  if (choice === ROUTE_LOCATION) return routeName ?? '';
  if (choice === NO_LOCATION) return 'None';
  return choice === CUSTOM_LOCATION ? 'Custom' : choice;
}
