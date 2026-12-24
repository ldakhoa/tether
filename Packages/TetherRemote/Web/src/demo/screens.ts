// The demo's devices and the screens of Lakeside, the sample app they run, as data.
//
// Every picture is a screenshot of Lakeside (Tools/LakesideDemo) on a simulator or an emulator,
// kept as WebP beside this file in `screens/` at `PICTURE_SCALE` pixels per point and made from a
// capture by `npm run screens` (scripts/screens.ts). Lakeside's photos come from Unsplash and are
// credited in Tools/LakesideDemo/README.md.
//
// A device has one layout per way it is held (`portrait`, and `landscape` if it turns). A layout
// gives, in points of the upright screen:
//   - `pictures`: the screenshot for each picture name, in light and dark appearance;
//   - `places`: where each control is, which is where a tap reaches it and where the demo draws
//     what changes on it (a busy button, typed text, the heart);
//   - `texts`: where the screen's main texts are, for the accessibility and view tools;
//   - `cuts`: for a picture that holds only part of its capture, which part.
// The rectangles are the frames Lakeside's own elements report on the capture (for the round back
// and heart buttons, their touch targets). The flow, which screen shows which picture and where
// each control leads, is `FLOW` below and is the same on every device. Replacing a screenshot
// needs only a new capture of the same name and shape; moving a control needs only its rectangle
// here.
//
// Some screens change in place: a row of Your trip once pressed, House rules once agreed to. Their
// captures differ from the plain screen only inside those rows, so the demo keeps just that part of
// them (a cut) and draws it over the plain screen's picture.

import { IPHONE_ID } from './identity.ts';

/** `[x, y, width, height]` in points of the upright screen. */
export type Box = readonly [number, number, number, number];

export type Appearance = 'light' | 'dark';

/** The screens Lakeside shows, which are also the names posted to the page's parent. */
export type ScreenName =
  | 'signin'
  | 'signing-in'
  | 'stays'
  | 'listing'
  | 'reserving'
  | 'booked'
  | 'trip'
  | 'offline'
  | 'rules'
  | 'checkin';

export const SCREEN_NAMES: readonly ScreenName[] = [
  'signin', 'signing-in', 'stays', 'listing', 'reserving', 'booked', 'trip', 'offline', 'rules',
  'checkin',
];

/**
 * A screenshot. `signinError` shows the sign-in form with its error line; `tripSet` is Your trip
 * with both rows pressed ("Reminder set", "20 km away") and `rulesAgreed` is House rules agreed
 * to, each kept only as the cut that differs from the plain screen.
 */
export type PictureName =
  | 'listing' | 'booked' | 'trip' | 'offline' | 'stays' | 'signin' | 'signinError' | 'rules'
  | 'checkin' | 'tripSet' | 'rulesAgreed';

/** The file of each picture, after the layout's prefix: `iphone-light-trip-set.webp`. */
const PICTURE_FILES: Record<PictureName, string> = {
  listing: 'listing', booked: 'booked', trip: 'trip', offline: 'offline', stays: 'stays',
  signin: 'signin', signinError: 'signin-wrong', rules: 'rules', checkin: 'checkin',
  tripSet: 'trip-set', rulesAgreed: 'rules-agreed',
};

/** The controls Lakeside's screens have. */
export type PlaceName =
  | 'back' | 'heart' | 'reserve' | 'viewTrip' | 'done' | 'tryAgain' | 'stay' | 'signOut'
  | 'email' | 'password' | 'signIn' | 'errorLine' | 'staysHeart'
  | 'checkIn' | 'houseRules' | 'remindMe' | 'showDistance' | 'agree';

/** What a tap on a control does. */
export type Action =
  | { go: ScreenName }
  | {
    do: 'reserve' | 'favorite' | 'signIn' | 'signOut' | 'focusEmail' | 'focusPassword' | 'remind'
      | 'locate' | 'agree';
  };

export interface Control {
  place: PlaceName;
  /** What VoiceOver calls it, and TalkBack unless `androidLabel` says otherwise. */
  label: string;
  androidLabel?: string;
  /** Lakeside's accessibility identifier; a button in a web page has none. */
  identifier?: string;
  role: 'Button' | 'TextField' | 'SecureTextField';
  /** What a tap does. */
  action: Action;
}

export interface ScreenFlow {
  picture: PictureName;
  /** The picture's controls, in reading order. */
  controls: readonly Control[];
  /** The texts the tools list, by `texts` entry. */
  texts: readonly TextName[];
  /** Whether the screen shows the listing's heart. */
  heart: boolean;
}

export type TextName =
  | 'listingTitle' | 'location' | 'rating' | 'dates' | 'guests' | 'total'
  | 'outcomeTitle' | 'outcomeMessage' | 'tripStatus' | 'tripTitle' | 'tripCode' | 'tripDates'
  | 'tripTotal' | 'staysTitle' | 'signInTitle' | 'rulesTitle' | 'ruleArrival' | 'ruleArrivalDetail'
  | 'ruleQuiet' | 'ruleQuietDetail' | 'ruleBoats' | 'ruleBoatsDetail' | 'ruleStove' | 'ruleStoveDetail'
  | 'rulesStatus' | 'rulesThanks' | 'checkInCamera' | 'checkInTitle' | 'checkInHint';

/**
 * What each text says and its identifier, the same on every device but where `androidLabel` gives
 * what TalkBack reads instead. `role` is for an element that is not a text: Check in's camera area,
 * which says why it shows nothing.
 */
export const TEXTS: Record<TextName, { label: string; androidLabel?: string; identifier?: string; heading?: boolean; role?: 'Other' }> = {
  listingTitle: { label: 'Lakeside Cabin', identifier: 'listing_title', heading: true },
  location: { label: 'Dolomites, Italy', identifier: 'location' },
  rating: { label: 'Rated 4.9 out of 5', androidLabel: '4.9', identifier: 'rating' },
  dates: { label: 'Dates, Jun 12 – 15', identifier: 'dates' },
  guests: { label: 'Guests, 2 adults', identifier: 'guests' },
  total: { label: 'Total, $384', identifier: 'total' },
  outcomeTitle: { label: 'You’re booked!', identifier: 'outcome_title', heading: true },
  outcomeMessage: { label: 'Lakeside Cabin · Jun 12 – 15', identifier: 'outcome_message' },
  tripStatus: { label: 'Confirmed', identifier: 'trip_status' },
  tripTitle: { label: 'Your trip', identifier: 'trip_title', heading: true },
  tripCode: { label: 'Confirmation, LK-2048', identifier: 'trip_code' },
  tripDates: { label: 'Dates, Jun 12 – 15', identifier: 'trip_dates' },
  tripTotal: { label: 'Paid, $384', identifier: 'trip_total' },
  staysTitle: { label: 'Stays', heading: true },
  signInTitle: { label: 'Welcome back', identifier: 'sign_in_title', heading: true },
  rulesTitle: { label: 'House rules', identifier: 'house_rules_title', heading: true },
  ruleArrival: { label: 'Check in after 3 pm' },
  ruleArrivalDetail: { label: 'The key is in the lockbox by the dock.' },
  ruleQuiet: { label: 'Quiet after 10 pm' },
  ruleQuietDetail: { label: 'Sound carries across the water.' },
  ruleBoats: { label: 'Boats back by dusk' },
  ruleBoatsDetail: { label: 'Life jackets hang in the boathouse.' },
  ruleStove: { label: 'Leave the stove cold' },
  ruleStoveDetail: { label: 'Let the fire burn out before you go.' },
  rulesStatus: { label: 'Please read and agree before you arrive.' },
  // The status line once the rules are agreed to.
  rulesThanks: { label: 'Thanks. See you at the lake.' },
  // A simulator has no camera, and the capture says so.
  checkInCamera: { label: 'This device has no camera', identifier: 'check_in_camera', role: 'Other' },
  checkInTitle: { label: 'Check in', identifier: 'check_in_title', heading: true },
  checkInHint: { label: 'Point the camera at the code on your confirmation.', identifier: 'check_in_hint' },
};

/**
 * What a control is called once pressed, and whether it can be pressed again: the rows of Your
 * trip and the agree button of House rules change in place.
 */
export const PRESSED: Partial<Record<PlaceName, { label: string; enabled: boolean }>> = {
  remindMe: { label: 'Reminder set', enabled: true },
  showDistance: { label: '20 km away', enabled: true },
  agree: { label: 'Agreed', enabled: false },
};

const back: Control = { place: 'back', label: 'Back', identifier: 'back', role: 'Button', action: { go: 'stays' } };
const heart: Control = {
  place: 'heart', label: 'Save to favorites', identifier: 'save_favorite', role: 'Button', action: { do: 'favorite' },
};
const signInForm: readonly Control[] = [
  { place: 'email', label: 'Email', identifier: 'email', role: 'TextField', action: { do: 'focusEmail' } },
  { place: 'password', label: 'Password', identifier: 'password', role: 'SecureTextField', action: { do: 'focusPassword' } },
  { place: 'signIn', label: 'Sign in', identifier: 'sign_in', role: 'Button', action: { do: 'signIn' } },
];
const listingTexts: readonly TextName[] = ['listingTitle', 'location', 'rating', 'dates', 'guests', 'total'];

/** Lakeside's flow: the picture each screen shows and where its controls lead. */
export const FLOW: Record<ScreenName, ScreenFlow> = {
  signin: { picture: 'signin', controls: signInForm, texts: ['signInTitle'], heart: false },
  // While signing in the button is busy and nothing else reacts.
  'signing-in': { picture: 'signin', controls: [], texts: ['signInTitle'], heart: false },
  stays: {
    picture: 'stays',
    controls: [
      { place: 'signOut', label: 'Sign out', identifier: 'sign_out', role: 'Button', action: { do: 'signOut' } },
      {
        place: 'stay', label: 'Lakeside Cabin, Dolomites, Italy · ★ 4.9, $128 night · $384 total',
        androidLabel: 'Lakeside Cabin, Dolomites, Italy, rated 4.9, $128 a night',
        identifier: 'stay_lakeside_cabin', role: 'Button', action: { go: 'listing' },
      },
      // Check in is on Apple devices only: a layout without its place leaves it out.
      { place: 'checkIn', label: 'Check in', identifier: 'check_in', role: 'Button', action: { go: 'checkin' } },
      { place: 'houseRules', label: 'House rules', identifier: 'house_rules', role: 'Button', action: { go: 'rules' } },
    ],
    texts: ['staysTitle'],
    heart: false,
  },
  listing: {
    picture: 'listing',
    controls: [back, heart, { place: 'reserve', label: 'Reserve', identifier: 'reserve', role: 'Button', action: { do: 'reserve' } }],
    texts: listingTexts,
    heart: true,
  },
  reserving: { picture: 'listing', controls: [back, heart], texts: listingTexts, heart: true },
  booked: {
    picture: 'booked',
    controls: [back, heart, { place: 'viewTrip', label: 'View trip', identifier: 'outcome_action', role: 'Button', action: { go: 'trip' } }],
    texts: ['outcomeTitle', 'outcomeMessage'],
    heart: true,
  },
  trip: {
    picture: 'trip',
    controls: [
      back,
      heart,
      { place: 'remindMe', label: 'Remind me', identifier: 'trip_reminder', role: 'Button', action: { do: 'remind' } },
      { place: 'showDistance', label: 'Show distance', identifier: 'trip_distance', role: 'Button', action: { do: 'locate' } },
      { place: 'done', label: 'Done', identifier: 'trip_done', role: 'Button', action: { go: 'listing' } },
    ],
    texts: ['tripStatus', 'tripTitle', 'tripCode', 'tripDates', 'tripTotal'],
    heart: true,
  },
  offline: {
    picture: 'offline',
    controls: [back, heart, { place: 'tryAgain', label: 'Try again', identifier: 'outcome_action', role: 'Button', action: { do: 'reserve' } }],
    texts: [],
    heart: true,
  },
  rules: {
    picture: 'rules',
    // "I agree" is a button of the web page the screen shows, which has no identifier.
    controls: [back, { place: 'agree', label: 'I agree', role: 'Button', action: { do: 'agree' } }],
    // A layout leaves out the rules it shows scrolled out of sight.
    texts: [
      'rulesTitle', 'ruleArrival', 'ruleArrivalDetail', 'ruleQuiet', 'ruleQuietDetail', 'ruleBoats',
      'ruleBoatsDetail', 'ruleStove', 'ruleStoveDetail', 'rulesStatus',
    ],
    heart: false,
  },
  // Check in is on Apple devices only. Its camera area shows nothing on a simulator.
  checkin: { picture: 'checkin', controls: [back], texts: ['checkInCamera', 'checkInTitle', 'checkInHint'], heart: false },
};

/** How a layout's text fields and buttons look, for drawing typed text and busy buttons. */
export interface Styles {
  /** The family for drawn text: the system's on Apple devices, Roboto's look on Android. */
  font: string;
  fieldText: Record<Appearance, string>;
  placeholder: Record<Appearance, string>;
  fieldFill: Record<Appearance, string>;
  /** Text size in fields, and its distance from the field's left edge. */
  fieldFont: number;
  fieldInset: number;
  button: Record<Appearance, string>;
  buttonFont: number;
  error: Record<Appearance, string>;
  errorFont: number;
  /** The background behind the error line. */
  sheet: Record<Appearance, string>;
  /** The colour of a saved heart. */
  heartColor: Record<Appearance, string>;
  /** How wide the heart in the heart button is, in points. */
  heartSize: number;
}

export interface Layout {
  /** The upright screen in points; the pictures have this size in pixels. */
  size: { width: number; height: number };
  pictures: Record<Appearance, Partial<Record<PictureName, URL>>>;
  places: Partial<Record<PlaceName, Box>>;
  /** Where the fields are on the sign-in form with its error line, when they move for it. */
  errorPlaces?: { email: Box; password: Box };
  texts: Partial<Record<TextName, Box>>;
  /** Where texts are on the sign-in form with its error line, when they move for it. */
  errorTexts?: Partial<Record<TextName, Box>>;
  /**
   * The pictures that hold only part of their capture, `tripSet` and `rulesAgreed`: where that
   * part is on the screen. A picture without a cut holds the whole screen.
   */
  cuts?: Partial<Record<PictureName, Box>>;
  /**
   * The heart button's round disc, centred in `places.heart`: its radius in points. A saved or an
   * empty heart is put in the disc alone, so it suits any photo behind the button.
   */
  heartRadius: number;
  /** Pictures that show the heart saved; the others show it empty. */
  savedHeartIn: readonly PictureName[];
  /**
   * Where a saved or an empty heart can be copied from, when a picture shows the other one. Without
   * a picture of a saved heart the demo draws one.
   */
  heartFrom: { saved?: PictureName; empty: PictureName };
  /** Stays shows the saved listing's heart on its row (Apple only); in the pictures that show it. */
  staysHeartIn?: readonly Appearance[];
  styles: Styles;
}

export interface DeviceSpec {
  id: string;
  /** The name Tether lists, which is the model's on a fresh simulator or emulator. */
  name: string;
  modelName: string;
  kind: 'simulator' | 'emulator' | 'physical';
  platform: 'ios' | 'android';
  osVersion: string;
  /** Pixels per point of the stream at its sharpest, which is the pictures' `PICTURE_SCALE`. */
  scale: number;
  portrait: Layout;
  /** The landscape layout, for a device that turns; it has pictures in light appearance only. */
  landscape?: Layout;
  /**
   * A foldable's inner display, in use while it is open; `portrait` is then its cover display. The
   * inner display is portrait natively and held on its side, so its layout is landscape.
   */
  inner?: Layout;
  /** Lakeside's id on this platform. */
  bundleId: string;
  /** Lakeside's process, for the logs. */
  process: string;
  /** The keyboard's key for submitting, as the platform names it in the log. */
  platformName: 'ios' | 'android';
}

/** Pixels per point of the pictures in `screens/`, made by `npm run screens`. */
export const PICTURE_SCALE = 2;

const picture = (file: string) => new URL(`./screens/${file}.webp`, import.meta.url);

/** A layout's pictures, `<prefix>-<appearance>-<file>.webp`, for the names it has in each appearance. */
function pictures(prefix: string, names: Partial<Record<Appearance, readonly PictureName[]>>): Layout['pictures'] {
  const of = (appearance: Appearance) => Object.fromEntries((names[appearance] ?? []).map((name) =>
    [name, picture(`${prefix}-${appearance}-${PICTURE_FILES[name]}`)]));
  return { light: of('light'), dark: of('dark') };
}

/** The pictures every layout has. */
const COMMON: readonly PictureName[] = ['listing', 'booked', 'trip', 'offline', 'stays', 'signin', 'rules', 'tripSet', 'rulesAgreed'];
/** Apple devices also have Check in. */
const APPLE: readonly PictureName[] = [...COMMON, 'checkin'];

const appleStyles: Styles = {
  font: '-apple-system, BlinkMacSystemFont, "SF Pro Text", "Helvetica Neue", system-ui, sans-serif',
  fieldText: { light: '#000000', dark: '#ffffff' },
  placeholder: { light: '#c4c4c7', dark: '#5b5c62' },
  fieldFill: { light: '#f6f7f8', dark: '#22242b' },
  fieldFont: 17,
  fieldInset: 16,
  button: { light: '#105bff', dark: '#105bff' },
  buttonFont: 17,
  error: { light: '#e0382b', dark: '#ff6452' },
  errorFont: 15,
  sheet: { light: '#ffffff', dark: '#16171c' },
  heartColor: { light: '#ff3c5c', dark: '#ff3c5c' },
  heartSize: 16,
};

const androidStyles: Styles = {
  ...appleStyles,
  font: 'Roboto, "Google Sans", system-ui, -apple-system, sans-serif',
  placeholder: { light: '#797d87', dark: '#8a8e98' },
  fieldFont: 16,
  fieldInset: 17,
  buttonFont: 16,
  errorFont: 13,
  sheet: { light: '#ffffff', dark: '#16171c' },
  heartSize: 16.5,
};

/** The iPhone Duo's error line is narrower than the iPhone's, between the password and the button. */
const duoStyles: Styles = { ...appleStyles, errorFont: 13 };

const IPHONE = IPHONE_ID;
const DUO = '00000000-0000-0000-0000-00000000A002';
const PIXEL = '00000000-0000-0000-0000-00000000A003';

/** The devices of the demo, in the order the sidebar lists them. */
export const DEVICES: readonly DeviceSpec[] = [
  {
    id: IPHONE,
    name: 'iPhone 17',
    modelName: 'iPhone 17',
    kind: 'simulator',
    platform: 'ios',
    osVersion: '26.3',
    scale: PICTURE_SCALE,
    bundleId: 'com.example.LakesideDemo',
    process: 'LakesideDemo',
    platformName: 'ios',
    portrait: {
      size: { width: 402, height: 874 },
      // Only the iPhone has a picture of a wrong password.
      pictures: pictures('iphone', { light: [...APPLE, 'signinError'], dark: [...APPLE, 'signinError'] }),
      places: {
        back: [12, 66, 44, 44],
        heart: [346, 66, 44, 44],
        reserve: [20, 742, 362, 52],
        viewTrip: [20, 776, 362, 52],
        done: [20, 776, 362, 52],
        tryAgain: [20, 776, 362, 52],
        stay: [16, 168, 370, 106],
        signOut: [295, 66, 87, 36],
        staysHeart: [328, 214, 16, 15],
        checkIn: [16, 326, 370, 54],
        houseRules: [16, 380, 370, 54],
        remindMe: [20, 655, 362, 52],
        showDistance: [20, 708, 362, 52],
        agree: [20, 764, 362, 48],
        email: [20, 646, 362, 50],
        password: [20, 710, 362, 50],
        signIn: [20, 776, 362, 52],
        // The line the capture shows is shorter than some of the demo's: the whole width is free.
        errorLine: [20, 742, 362, 18],
      },
      errorPlaces: { email: [20, 614, 362, 50], password: [20, 678, 362, 50] },
      texts: {
        listingTitle: [20, 528, 186, 38],
        location: [35, 572, 106, 20],
        rating: [341, 572, 41, 20],
        dates: [20, 625, 88, 44],
        guests: [218, 625, 63, 44],
        total: [20, 700, 362, 26],
        outcomeTitle: [130, 622, 142, 28],
        outcomeMessage: [104, 656, 194, 20],
        tripStatus: [21, 417, 102, 20],
        tripTitle: [20, 443, 101, 38],
        tripCode: [20, 538, 79, 44],
        tripDates: [218, 538, 88, 44],
        tripTotal: [20, 613, 362, 26],
        staysTitle: [16, 120, 90, 43],
        signInTitle: [20, 590, 180, 38],
        rulesTitle: [20, 397, 144, 38],
        ruleArrival: [20, 458, 149, 20],
        ruleArrivalDetail: [20, 481, 243, 18],
        ruleQuiet: [20, 526, 132, 20],
        ruleQuietDetail: [20, 549, 204, 18],
        ruleBoats: [20, 594, 148, 20],
        ruleBoatsDetail: [20, 617, 225, 18],
        ruleStove: [20, 662, 155, 20],
        ruleStoveDetail: [20, 685, 226, 18],
        rulesStatus: [20, 733, 261, 18],
        rulesThanks: [20, 733, 189, 18],
        checkInCamera: [0, 0, 402, 738],
        checkInTitle: [20, 734, 106, 38],
        checkInHint: [20, 782, 285, 46],
      },
      errorTexts: { signInTitle: [20, 559, 180, 38] },
      // Your trip's two rows, and House rules' status line and button.
      cuts: { tripSet: [20, 655, 362, 105], rulesAgreed: [20, 731, 362, 83] },
      heartRadius: 18,
      // Booked and Trip were captured with the listing saved, the other screens with it not.
      savedHeartIn: ['booked', 'trip'],
      heartFrom: { saved: 'booked', empty: 'listing' },
      staysHeartIn: ['dark'],
      styles: appleStyles,
    },
  },
  {
    id: DUO,
    name: 'iPhone Duo',
    modelName: 'iPhone Duo',
    kind: 'simulator',
    platform: 'ios',
    // The first iOS with an iPhone Duo simulator.
    osVersion: '27.1',
    scale: PICTURE_SCALE,
    bundleId: 'com.example.LakesideDemo',
    process: 'LakesideDemo',
    platformName: 'ios',
    // The cover display, in use while the Duo is closed.
    portrait: {
      size: { width: 466, height: 678 },
      pictures: pictures('duo-cover', { light: APPLE, dark: APPLE }),
      places: {
        back: [12, 4, 44, 44],
        heart: [326, 4, 44, 44],
        reserve: [20, 546, 342, 52],
        viewTrip: [20, 580, 342, 52],
        done: [20, 580, 342, 52],
        tryAgain: [20, 580, 342, 52],
        stay: [20, 82, 362, 106],
        signOut: [291, 30, 87, 36],
        // Where the iPhone shows a saved listing's heart on its row: left of the chevron.
        staysHeart: [320, 128, 16, 15],
        checkIn: [20, 240, 362, 54],
        houseRules: [20, 294, 362, 54],
        remindMe: [20, 459, 342, 52],
        showDistance: [20, 512, 342, 52],
        agree: [20, 567, 342, 49],
        email: [20, 450, 342, 50],
        password: [20, 514, 342, 50],
        signIn: [20, 580, 342, 52],
        // There is no capture of a wrong password: the demo writes the line between the
        // password and the button.
        errorLine: [20, 564, 342, 16],
      },
      texts: {
        listingTitle: [20, 332, 186, 38],
        location: [35, 376, 106, 20],
        rating: [321, 376, 41, 20],
        dates: [20, 429, 88, 44],
        guests: [208, 429, 63, 44],
        total: [20, 504, 342, 26],
        outcomeTitle: [120, 426, 142, 28],
        outcomeMessage: [94, 460, 194, 20],
        tripStatus: [21, 221, 102, 20],
        tripTitle: [20, 247, 101, 38],
        tripCode: [20, 342, 79, 44],
        tripDates: [208, 342, 88, 44],
        tripTotal: [20, 417, 342, 26],
        staysTitle: [20, 29, 74, 38],
        signInTitle: [20, 394, 180, 38],
        rulesTitle: [20, 196, 144, 38],
        ruleArrival: [20, 257, 149, 21],
        ruleArrivalDetail: [20, 281, 243, 19],
        ruleQuiet: [20, 326, 132, 21],
        ruleQuietDetail: [20, 350, 204, 19],
        ruleBoats: [20, 395, 148, 21],
        ruleBoatsDetail: [20, 419, 225, 19],
        ruleStove: [20, 464, 155, 21],
        ruleStoveDetail: [20, 488, 226, 19],
        rulesStatus: [20, 536, 261, 19],
        rulesThanks: [20, 536, 189, 19],
        checkInCamera: [0, 0, 466, 542],
        checkInTitle: [20, 538, 106, 38],
        checkInHint: [20, 586, 285, 46],
      },
      cuts: { tripSet: [20, 459, 342, 105], rulesAgreed: [20, 534, 342, 84] },
      heartRadius: 18,
      savedHeartIn: [],
      heartFrom: { empty: 'listing' },
      staysHeartIn: [],
      styles: duoStyles,
    },
    inner: {
      size: { width: 951, height: 669 },
      pictures: pictures('duo-inner', { light: APPLE, dark: APPLE }),
      places: {
        back: [12, 12, 44, 44],
        heart: [420, 12, 44, 44],
        reserve: [508, 381, 327, 52],
        viewTrip: [508, 416, 327, 52],
        done: [508, 471, 327, 52],
        tryAgain: [508, 416, 327, 52],
        stay: [20, 82, 847, 106],
        signOut: [776, 30, 87, 36],
        staysHeart: [805, 128, 16, 15],
        checkIn: [20, 240, 847, 54],
        houseRules: [20, 294, 847, 54],
        remindMe: [508, 350, 327, 52],
        showDistance: [508, 403, 327, 52],
        agree: [507, 470, 328, 49],
        email: [508, 254, 327, 50],
        password: [508, 318, 327, 50],
        signIn: [508, 384, 327, 52],
        errorLine: [508, 368, 327, 16],
      },
      texts: {
        listingTitle: [508, 168, 186, 37],
        location: [523, 211, 106, 20],
        rating: [794, 211, 41, 20],
        dates: [508, 264, 88, 44],
        guests: [688, 264, 64, 44],
        total: [508, 339, 327, 26],
        outcomeTitle: [600, 262, 142, 28],
        outcomeMessage: [575, 296, 193, 20],
        tripStatus: [509, 112, 102, 20],
        tripTitle: [508, 138, 101, 38],
        tripCode: [508, 233, 78, 44],
        tripDates: [688, 233, 88, 44],
        tripTotal: [508, 308, 327, 26],
        staysTitle: [20, 29, 74, 38],
        signInTitle: [508, 199, 180, 37],
        rulesTitle: [508, 100, 144, 38],
        ruleArrival: [507, 160, 149, 21],
        ruleArrivalDetail: [507, 184, 243, 19],
        ruleQuiet: [507, 229, 132, 21],
        ruleQuietDetail: [507, 253, 204, 19],
        ruleBoats: [507, 298, 148, 21],
        ruleBoatsDetail: [507, 322, 225, 19],
        ruleStove: [507, 367, 155, 21],
        ruleStoveDetail: [507, 391, 226, 19],
        rulesStatus: [507, 439, 261, 19],
        rulesThanks: [507, 439, 189, 19],
        checkInCamera: [0, 0, 476, 669],
        checkInTitle: [508, 271, 106, 38],
        checkInHint: [508, 318, 285, 46],
      },
      cuts: { tripSet: [508, 350, 327, 105], rulesAgreed: [507, 437, 328, 85] },
      heartRadius: 18,
      savedHeartIn: [],
      heartFrom: { empty: 'listing' },
      staysHeartIn: [],
      styles: duoStyles,
    },
  },
  {
    id: PIXEL,
    name: 'Pixel 9',
    modelName: 'Pixel 9',
    kind: 'emulator',
    platform: 'android',
    osVersion: '16',
    scale: PICTURE_SCALE,
    bundleId: 'com.example.lakeside',
    process: 'com.example.lakeside',
    platformName: 'android',
    portrait: {
      size: { width: 393, height: 851 },
      pictures: pictures('pixel', { light: COMMON, dark: COMMON }),
      places: {
        back: [10, 54, 48, 48],
        heart: [334, 54, 48, 48],
        reserve: [20, 723, 353, 52],
        viewTrip: [20, 759, 353, 52],
        done: [20, 759, 353, 52],
        tryAgain: [20, 759, 353, 52],
        stay: [20, 126, 353, 88],
        signOut: [290, 62, 83, 48],
        houseRules: [20, 267, 353, 56],
        remindMe: [20, 651, 353, 48],
        showDistance: [20, 699, 353, 48],
        agree: [20, 746, 353, 49],
        email: [20, 630, 353, 50],
        password: [20, 694, 353, 51],
        signIn: [20, 759, 353, 52],
        errorLine: [20, 745, 353, 14],
      },
      texts: {
        listingTitle: [20, 511, 353, 37],
        location: [39, 554, 298, 19],
        rating: [337, 554, 36, 19],
        dates: [20, 606, 176, 43],
        guests: [197, 606, 176, 43],
        total: [20, 680, 353, 27],
        outcomeTitle: [20, 605, 353, 30],
        outcomeMessage: [20, 641, 353, 19],
        tripStatus: [20, 422, 85, 18],
        tripTitle: [20, 446, 353, 38],
        tripCode: [20, 540, 176, 43],
        tripDates: [197, 540, 176, 43],
        tripTotal: [20, 614, 353, 27],
        staysTitle: [20, 64, 270, 42],
        signInTitle: [20, 574, 353, 38],
        rulesTitle: [20, 374, 353, 38],
        ruleArrival: [20, 436, 353, 23],
        ruleArrivalDetail: [20, 461, 231, 18],
        ruleQuiet: [20, 504, 353, 24],
        ruleQuietDetail: [20, 530, 196, 18],
        ruleBoats: [20, 573, 353, 23],
        ruleBoatsDetail: [20, 599, 217, 17],
        ruleStove: [20, 641, 353, 24],
        ruleStoveDetail: [20, 668, 214, 17],
        rulesStatus: [20, 714, 353, 21],
        rulesThanks: [20, 714, 353, 21],
      },
      cuts: { tripSet: [20, 651, 353, 96], rulesAgreed: [20, 712, 353, 85] },
      heartRadius: 12,
      savedHeartIn: [],
      heartFrom: { empty: 'listing' },
      styles: androidStyles,
    },
    landscape: {
      size: { width: 851, height: 393 },
      pictures: pictures('pixel-landscape', { light: COMMON }),
      places: {
        back: [10, 28, 48, 48],
        heart: [367, 28, 48, 48],
        reserve: [458, 260, 361, 52],
        viewTrip: [458, 296, 361, 52],
        done: [458, 302, 362, 52],
        tryAgain: [458, 296, 361, 52],
        stay: [20, 100, 811, 88],
        signOut: [748, 36, 83, 48],
        houseRules: [20, 242, 811, 56],
        // Your trip's rows sit side by side above Done.
        remindMe: [458, 246, 181, 48],
        showDistance: [638, 246, 181, 48],
        agree: [458, 306, 362, 50],
        email: [458, 134, 361, 50],
        password: [458, 198, 361, 50],
        signIn: [458, 262, 361, 52],
        errorLine: [458, 248, 361, 14],
      },
      texts: {
        listingTitle: [458, 48, 361, 38],
        location: [476, 92, 307, 18],
        rating: [783, 92, 36, 18],
        dates: [458, 144, 180, 42],
        guests: [638, 144, 181, 42],
        total: [458, 218, 361, 26],
        outcomeTitle: [458, 142, 361, 30],
        outcomeMessage: [458, 178, 361, 19],
        tripStatus: [458, 38, 85, 19],
        tripTitle: [458, 64, 361, 37],
        tripCode: [458, 147, 180, 43],
        tripDates: [638, 147, 181, 43],
        tripTotal: [458, 213, 361, 27],
        staysTitle: [20, 38, 728, 43],
        signInTitle: [458, 78, 361, 38],
        // House rules scrolls above its status line and button: the rules below "Boats back by
        // dusk" are out of sight, and the tools leave them out.
        rulesTitle: [458, 48, 361, 38],
        ruleArrival: [458, 110, 362, 23],
        ruleArrivalDetail: [458, 134, 231, 18],
        ruleQuiet: [458, 178, 362, 24],
        ruleQuietDetail: [458, 203, 196, 18],
        ruleBoats: [458, 246, 362, 23],
        rulesStatus: [458, 279, 362, 21],
        rulesThanks: [458, 279, 362, 21],
      },
      cuts: { tripSet: [458, 246, 362, 48], rulesAgreed: [457, 277, 363, 81] },
      heartRadius: 12,
      savedHeartIn: [],
      heartFrom: { empty: 'listing' },
      styles: androidStyles,
    },
  },
];

export { IPHONE_ID };
export const DUO_ID = DUO;
export const PIXEL_ID = PIXEL;

/** The name of a place's control, for the agent's summaries (`Tap "Reserve"`). */
export function controlLabel(screen: ScreenName, place: PlaceName): string | undefined {
  return FLOW[screen].controls.find((control) => control.place === place)?.label;
}
