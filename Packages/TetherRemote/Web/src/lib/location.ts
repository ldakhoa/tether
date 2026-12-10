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

// MARK: Typed numbers

/** A number as the Mac's Location fields read it, whatever the browser's language: a "−" minus
 *  sign is accepted, and so is one comma as the decimal point when there is no full stop. */
export function parseDecimal(text: string): number | null {
  let cleaned = text.trim().replaceAll('−', '-');
  if (!cleaned.includes('.') && cleaned.split(',').length === 2) cleaned = cleaned.replace(',', '.');
  if (!/^[+-]?(\d+\.?\d*|\.\d+)(e[+-]?\d+)?$/i.test(cleaned)) return null;
  const value = Number(cleaned);
  return Number.isFinite(value) ? value : null;
}

/** A number written as the Mac writes it into these fields: a full stop, no grouping, at most
 *  six decimals. */
export function formatDecimal(value: number): string {
  return String(Number(value.toFixed(6)));
}

/** The route speed the Mac accepts, in km/h: above 0 and at most 1,000. */
export function routeSpeed(text: string): number | null {
  const value = parseDecimal(text);
  return value !== null && value > 0 && value <= 1000 ? value : null;
}

export const ROUTE_SPEED_MESSAGE = 'Enter a speed above 0 km/h.';

/** The Mac's message for the first problem with typed coordinates, or null when both are fine. */
export function coordinatesMessage(latitude: string, longitude: string): string | null {
  const check = (text: string, axis: string, limit: number, range: string) => {
    if (!text.trim()) return `Enter a ${axis}.`;
    const value = parseDecimal(text);
    if (value === null) return `The ${axis} must be a number.`;
    return Math.abs(value) <= limit ? null : `The ${axis} must be between ${range}.`;
  };
  return check(latitude, 'latitude', 90, '−90 and 90') ?? check(longitude, 'longitude', 180, '−180 and 180');
}

// MARK: Route speeds

export interface RouteSpeedPreset {
  name: string;
  kilometresPerHour: number;
}

/** The route editor's speed presets, the Mac's. */
export const ROUTE_SPEED_PRESETS: readonly RouteSpeedPreset[] = [
  { name: 'Walking', kilometresPerHour: 5 },
  { name: 'Cycling', kilometresPerHour: 18 },
  { name: 'Driving', kilometresPerHour: 50 },
];

/** The speed the route editor starts with, in km/h: walking, as on the Mac. */
export const DEFAULT_ROUTE_SPEED = '5';

/** The value the route editor's segments show for a typed speed. */
export const CUSTOM_ROUTE_SPEED = 'Custom';

/** The preset a typed speed matches, or Custom. */
export function routeSpeedChoice(text: string): string {
  const speed = routeSpeed(text);
  return ROUTE_SPEED_PRESETS.find((preset) => preset.kilometresPerHour === speed)?.name ?? CUSTOM_ROUTE_SPEED;
}

/** The segments: the presets, then Custom while the typed speed is none of them. */
export function routeSpeedSegments(text: string): Array<{ value: string; label: string }> {
  const segments = ROUTE_SPEED_PRESETS.map(({ name }) => ({ value: name, label: name }));
  if (routeSpeedChoice(text) === CUSTOM_ROUTE_SPEED) segments.push({ value: CUSTOM_ROUTE_SPEED, label: CUSTOM_ROUTE_SPEED });
  return segments;
}
