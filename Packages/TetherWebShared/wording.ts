// The tools answer agents, so some answers say which tool to call or which argument to pass.
// Someone at the page cannot do that, so the page puts those sentences in its own words. The tools'
// answers themselves stay as they are.

const REWORDINGS: ReadonlyArray<[RegExp, string]> = [
  // The keyboard
  [/The keyboard is showing, but it has no key that only closes it: its action key is "([^"]*)", which would submit the field or move on\. I left it alone\.[^]*?outside the field\./g,
    'The keyboard stays up: its “$1” key would submit the field or move on. Tap an empty part of the screen to close it.'],
  [/The keyboard is showing, but the tree shows no key that closes it\.[^]*?press its action key\./g,
    'The keyboard has no key that closes it. Tap an empty part of the screen outside the field.'],
  [/hide_keyboard cannot tell whether (.+?) shows a keyboard, or close one\./g,
    'Tether cannot tell whether $1 shows a keyboard, or close one.'],
  [/hide_keyboard needs the UI tree to find the keyboard, and (.+?) cannot give one\./g,
    'Tether cannot find the keyboard: $1 does not describe what is on its screen.'],
  [/toggle_keyboard works on iPhone and iPad simulators only, and (.+?) is not one\. Use hide_keyboard to close a keyboard\./g,
    'Only an iPhone or iPad simulator has this toggle, and $1 is not one.'],
  // Apps, logs, the camera, push notifications and emulators
  [/: call wait_for with an element you expect to wait for it\./g, '.'],
  [/(?:Narrow with|Raise limit \(up to 1000\) or narrow with) process, subsystem, text, level or a smaller last_seconds(?: to see them)?\./g,
    'Narrow the filters to see them.'],
  [/launch an app with bundle_id to give it the camera\./g, 'give an app the camera from Tether on the Mac.'],
  [/name the app: give "bundle_id", or put its bundle id in the payload under "Simulator Target Bundle"\./g,
    'Choose an app, or put its bundle ID in the payload under “Simulator Target Bundle”.'],
  [/shutdown_device it first/g, 'shut it down first'],
  // Web views
  [/so use evaluate_webview_js to trigger the behaviour again, then read the console\./g,
    'so repeat what you did in the app, then read the console again.'],
  [/; pass a larger limit\)/g, ')'],
  [/ Call list_webviews to see why\./g, ''],
  [/Call list_webviews to see what is open now\./g, 'Refresh the web views to see what is open now.'],
  [/then call list_webviews, as the page's id changes\./g, 'then refresh the web views.'],
  [/with scroll \(or evaluate_webview_js with scrollIntoView\) and inspect it again\./g, 'and inspect it again.'],
  [/ \(describe_ui shows what is on screen\)/g, ''],
  [/; describe_ui shows what is on screen\./g, '.'],
  [/Pass a selector instead\./g, 'Inspect it by CSS selector instead.'],
  [/ Tap it with tap at this point\./g, ''],
  [/read the markup with get_webview_html, or check with evaluate_webview_js and document\.querySelectorAll\./g,
    "check it against the page's HTML."],
  // Network capture
  [/so call network_start first\./g, 'so start capture first.'],
];

/** A tool's reply or refusal, as the page shows it to a person. */
export function forPeople(text: string): string {
  let result = text;
  for (const [pattern, wording] of REWORDINGS) result = result.replace(pattern, wording);
  // "send_push_notification: …": a refusal that begins with the tool's own name.
  const prefix = /^[a-z]+(?:_[a-z]+)+: /.exec(result);
  if (!prefix) return result;
  const rest = result.slice(prefix[0].length);
  return rest.charAt(0).toUpperCase() + rest.slice(1);
}

/**
 * What the page says when a device refused a touch, a key or a button. Input has no reply, so the
 * host sends the reason by itself, once for a gesture; the page names the device it came from.
 */
export function inputRefusedNotice(deviceName: string | undefined, message: string): string {
  const reason = forPeople(message);
  return deviceName ? `${deviceName} did not take the input. ${reason}` : reason;
}

/** An error as the page shows it, with a tool's advice to agents put for a person. */
export function errorMessage(error: unknown) {
  return forPeople(error instanceof Error ? error.message : String(error));
}
