// The tools that drive a device and look into it beyond its screen: going back, the system's
// surfaces, the camera, debugging overlays, an emulator's calls and messages, the status bar,
// recording, web views, view inspection and crash reports. The demo's devices draw only Lakeside,
// so most of these are accepted and change nothing, and what would need more than a drawing is
// declined in a sentence.

import { FLOW } from './screens.ts';
import { json, type ToolOutput } from './network.ts';
import { refused, said } from './memory.ts';
import type { ToolDevice } from './tools.ts';
import { BIOMETRIC_ACTIONS, RADIOS, SPLIT_ACTIONS, timeZoneArguments } from '../lib/deviceSimulation.ts';

export function biometric(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  if (device.spec.kind !== 'simulator') return refused('Only an iOS simulator can simulate Face ID or Touch ID.');
  const { sensor, action } = args;
  if (sensor !== 'face_id' && sensor !== 'touch_id') return refused('Choose Face ID or Touch ID.');
  if (!BIOMETRIC_ACTIONS.some(([value]) => value === action)) return refused('Choose a biometric action.');
  const name = sensor === 'face_id' ? 'Face ID' : 'Touch ID';
  if (action === 'enroll' || action === 'unenroll') {
    device.memory.enrolled = action === 'enroll';
    return said(`${name} is now ${device.memory.enrolled ? 'enrolled' : 'unenrolled'}.`);
  }
  return said(`Sent a ${name} ${action} event. Lakeside does not ask for biometric authentication.`);
}

export function radio(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  if (device.spec.kind !== 'emulator') return refused('Connectivity changes need an Android emulator.');
  const choice = RADIOS.find(([name]) => name === args.radio);
  if (!choice || typeof args.enabled !== 'boolean') return refused('Choose a connection and turn it on or off.');
  device.memory.radios.set(choice[0], args.enabled);
  return said(`${choice[1]} is ${args.enabled ? 'on' : 'off'}. The demo keeps its simulated network connection.`);
}

export function timeZone(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  const checked = typeof args.zone === 'string' && timeZoneArguments(args.zone);
  if (!checked) return refused('Enter an IANA time zone such as Asia/Singapore, or reset.');
  device.memory.timeZone = checked.zone === 'reset' ? null : checked.zone;
  return said(device.memory.timeZone ? `Set the time zone to ${checked.zone}. The demo’s clock stays as drawn.`
    : 'Restored the default time zone.');
}

export function splitView(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  if (!device.foldable) return refused('Split View needs an iPad or iPhone Duo.');
  if (args.action !== 'status' && !SPLIT_ACTIONS.some(([value]) => value === args.action)) return refused('Choose a Split View action.');
  if (device.posture === 'closed') {
    const message = 'Open iPhone Duo in landscape to use Split View.';
    return args.action === 'status' ? said(message) : refused(message);
  }
  if (args.action === 'status') return said(`Full screen — ${device.spec.bundleId}.`);
  return refused('The demo’s iPhone Duo only runs Lakeside, so it cannot arrange two apps.');
}

export function gesture(): ToolOutput {
  return refused('The demo accepts single taps only. Choose a device with multi-touch input to try two-finger gestures.');
}

/** Validate the entire sequence before moving the hinge, then use the same animation as the toolbar. */
export function foldTimeline(device: ToolDevice, args: Record<string, unknown>): ToolOutput | Promise<ToolOutput> {
  if (!device.foldable) return refused(`${device.name} cannot fold.`);
  const frames = args.keyframes;
  if (!Array.isArray(frames) || frames.length < 2 || frames.length > 32) return refused('Choose 2 to 32 hinge angles.');
  let previous = -1;
  for (const frame of frames) {
    if (!Number.isInteger(frame?.at_ms) || frame.at_ms > 60_000 || (previous < 0 ? frame.at_ms !== 0 : frame.at_ms <= previous)
      || !Number.isFinite(frame.angle) || frame.angle < 0 || frame.angle > 180) {
      return refused('Start at zero and increase each time up to 60 seconds, with angles from 0° to 180°.');
    }
    previous = frame.at_ms;
  }
  return playFold(device, frames);
}

async function playFold(device: ToolDevice, frames: { angle: number; at_ms: number }[]): Promise<ToolOutput> {
  const start = performance.now();
  for (const frame of frames) {
    const delay = start + frame.at_ms - performance.now();
    if (delay > 0) await new Promise((resolve) => setTimeout(resolve, delay));
    await device.fold(frame.angle);
  }
  return said(`Set ${frames.length} hinge angles. The last target was ${frames.at(-1)!.angle}°.`);
}

export function goBack(device: ToolDevice): ToolOutput {
  const back = FLOW[device.app.state.screen].controls.find((control) => control.place === 'back');
  if (!back) return refused(`There is nowhere to go back to from this screen of Lakeside.`);
  device.app.perform(back);
  return said('Went back.');
}

export function hideKeyboard(device: ToolDevice): ToolOutput {
  return said(device.app.blur() ? 'Hid the keyboard.' : 'No keyboard is showing.');
}

/** Puts text on the device's pasteboard. The demo's devices have no text field that would take
 *  a paste, so `insert: true` is declined as a device with nothing focused would. */
export function pasteText(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  if (typeof args.text !== 'string' || !args.text) return refused('Give the text to put on the pasteboard.');
  if (args.insert !== false) return refused('Nothing on the screen takes a paste. Send it with insert set to false.');
  device.memory.pasteboard = args.text;
  return said("Copied the text to the device's pasteboard.");
}

/** The text on the device's pasteboard, as `get_pasteboard` gives it. */
export function pasteboard(device: ToolDevice): ToolOutput {
  return said(JSON.stringify({ text: device.memory.pasteboard }));
}

const SURFACES: Record<string, [string, string]> = {
  control_center: ['Control Center', 'Quick Settings'],
  notification_center: ['Notification Center', 'the notification shade'],
  spotlight: ['Spotlight', 'search'],
};

export function systemAction(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  const action = String(args.action ?? '');
  if (action === 'shake') return said('Shook the device.');
  if (action === 'touch_fingerprint') {
    return said('Touched the fingerprint sensor with finger 1. That only does something when the device has a screen lock and this finger is enrolled.');
  }
  if (!Object.hasOwn(SURFACES, action)) return refused(`system_action: there is no action ${action}.`);
  const name = SURFACES[action][device.spec.platform === 'android' ? 1 : 0];
  return refused(`The demo’s devices draw only Lakeside, so ${name} cannot be opened here.`);
}

export function rotateCrown(): ToolOutput {
  return refused('Only an Apple Watch has a Digital Crown, and the demo has none.');
}

export function cameraFeed(device: ToolDevice): ToolOutput {
  return said(json(device.memory.camera));
}

export function setCameraFeed(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  const { source, mirror } = args;
  if (source === 'placeholder' || source === 'off') {
    device.memory.camera = { ...device.memory.camera, source };
    return said(source === 'off'
      ? `Turned the camera of ${device.name} off; apps launched with it see black.`
      : `The camera of ${device.name} shows the animated test pattern.`);
  }
  if (source === undefined && (mirror === 'auto' || mirror === 'on' || mirror === 'off')) {
    device.memory.camera = { ...device.memory.camera, mirror };
    return said(`Set camera mirroring on ${device.name} to ${mirror}.`);
  }
  return refused('The demo’s camera shows a test pattern or nothing: it has no picture of its own to feed.');
}

export function setCoreAnimationDebug(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  const option = String(args.option ?? '');
  if (!['color_blended', 'color_copies', 'color_misaligned', 'color_offscreen', 'slow_animations'].includes(option)) {
    return refused(`set_ca_debug: there is no option ${option}.`);
  }
  return said(`Turned ${option} ${args.enabled === true ? 'on' : 'off'} on ${device.name}. The demo’s screens are drawn without it.`);
}

export function memoryWarning(): ToolOutput {
  return said('Sent a memory warning.');
}

const phoneNumber = (value: unknown) => typeof value === 'string' && /^\+?[0-9 ()-]{1,20}$/.test(value.trim()) ? value.trim() : null;

export function incomingCall(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  const number = phoneNumber(args.number);
  if (device.spec.kind !== 'emulator') return refused('incoming_call: only an Android emulator can be called.');
  if (!number) return refused('incoming_call: give a phone number.');
  if (args.action !== 'ring' && args.action !== 'end') return refused('incoming_call: action must be ring or end.');
  device.log('info', args.action === 'ring' ? 'call ringing' : 'call ended');
  return said(args.action === 'ring' ? `A call from ${number} is ringing.` : `Ended the call from ${number}, if there was one.`);
}

export function incomingSms(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  const number = phoneNumber(args.number);
  if (device.spec.kind !== 'emulator') return refused('incoming_sms: only an Android emulator takes a text message.');
  if (!number || typeof args.text !== 'string' || !args.text) return refused('incoming_sms: give a number and a message.');
  device.log('info', 'text message received');
  return said(`Delivered a text message from ${number}.`);
}

export function setStatusBar(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  const shown = Object.entries(args).filter(([name]) => name !== 'clean')
    .map(([name, value]) => `${name.replaceAll('_', ' ')} ${String(value)}`);
  if (args.clean === true && args.time === undefined) shown.unshift('time 9:41');
  if (!shown.length) return refused('set_status_bar: give something to show.');
  return said(`Set the status bar of ${device.name}: ${shown.join(', ')}. The demo’s screens keep the status bar they are drawn with.`);
}

export function clearStatusBar(device: ToolDevice): ToolOutput {
  return said(`Removed every status bar override of ${device.name}; it shows the real time, signal and battery.`);
}

export function startRecording(device: ToolDevice): ToolOutput {
  if (device.memory.recording) return refused(`${device.name} is already recording.`);
  device.memory.recording = true;
  return said(`Recording ${device.name}.`);
}

export function stopRecording(device: ToolDevice): ToolOutput {
  if (!device.memory.recording) return refused(`${device.name} is not recording.`);
  device.memory.recording = false;
  // The page shows the message as it is; with no `download`, it saves nothing.
  return said(json({ message: 'The demo’s devices are drawn in this page, so there is no movie to download.' }));
}

export function listWebViews(device: ToolDevice): ToolOutput {
  return said(`No inspectable web views on ${device.name}. Nothing on this device has inspectable web content: `
    + 'open a page in Safari, or launch an app that shows a web view, then list the web views again.');
}

export function webView(): ToolOutput {
  return refused('The demo’s Lakeside shows no web view to inspect.');
}

/** No app links LookinServer, so the View Inspector shows the screen's accessibility elements. */
export function lookinStatus(device: ToolDevice): ToolOutput {
  return said(json({
    device: device.name,
    foreground: device.spec.bundleId,
    apps: [],
    setup: 'To inspect an app’s views, link LookinServer into its Debug build and run it in the foreground.',
  }));
}

export function lookinDetail(): ToolOutput {
  return refused('The demo’s Lakeside is a drawing, so it has no views to read: the screen’s elements are shown instead.');
}

export function crashReports(): ToolOutput {
  return said(json({ reports: [] }));
}

export function crashReport(): ToolOutput {
  return refused('The demo’s devices have no crash reports.');
}
