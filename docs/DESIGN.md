# Tether's design

Tether puts a device on the screen and lets a person and an agent work on it together. No other
kind of app has quite that job, so Tether has its own answer to how it should look and behave. This
page is that answer, for whoever changes something a person sees: the Mac app, the iPhone and iPad
app, the browser page, the Linux window or the Fleet dashboard.

What Tether should do is in [Product](PRODUCT.md). The first versions of the Mac window took their
look from Xcode's Device Hub. That was a starting point and is not a target: judge a change by this
page and by the rest of Tether, not by how close it comes to another app.

## What we believe

### The device is the subject

People open Tether to look at a device, so the device gets the light, the colour and the space.
Everything else is quiet around it.

- The area around the device stays empty. A control goes there only if it acts on the device.
- The window is neutral, so the brightest thing in it is the app being tested.
- Do not say what the picture already says. A moving picture means the device is live. Words appear
  when it is not.
- A device is drawn as the object it is: its real outline, its buttons where they are, a fold that
  bends at the hinge.

### A person and an agent share one device

This is what makes Tether different, and the design has to make it feel safe.

- **An agent is never invisible.** While it works, its name is over the device and the device is
  marked in the list. What it did is listed beside the screen, newest first, in words a person can
  follow.
- **Both see the same thing.** There is no separate agent view with its own version of the truth.
- **A person can always step in.** Watching, touching and stopping stay possible while an agent
  works.

### Ask without taking over

Tether interrupts people for a living: approvals, sign-ins, passcodes. Each interruption has to be
worth it and easy to answer.

- A question floats above other windows without taking the keyboard or bringing Tether forward.
- It says what will happen, on which device and who asks, before it offers a button.
- The safe answer costs nothing. Closing the question or pressing Escape means no.
- A choice that lasts is never made in advance: "Don't ask again" starts unticked every time.
- When the person has to act on the device, the request sits over that device and leaves it usable.

### Calm until it matters

- Colour is a signal. If nothing needs attention, almost nothing is coloured.
- Nothing moves under the pointer. Hovering, loading or a new message must not push a control away
  from where the person was about to click.
- Show what is true now. An option that does not apply to this device is left out. One that is
  only unavailable for the moment is dimmed.

### Depth on request

Tether has a lot of tools. A first-time user should see a device and a few obvious buttons, and an
expert should reach everything without leaving the window.

- The first level is the device and its bar. The second is the inspector. The third is a window or
  sheet of its own, such as the View Inspector.
- Put a new tool at the deepest level where people will still find it. Moving it up later is easy;
  taking it away from the first level is not.
- Explain a technical term where it appears, with an info button beside it, and not in a guide only.

### One product in every place

The Mac app, the browser page and the Fleet dashboard are the same product seen from different
places. Names, icons, order, colours and shortcuts match. A person who knows one knows the others.
Each still behaves like a native of its platform: the iPhone and iPad app uses system navigation and
sheets, and does not shrink the Mac window onto a phone.

## The language

### Layout

The window has three parts, and each keeps its role.

| Part | Answers | Behaviour |
| --- | --- | --- |
| Sidebar | Which device? | Fixed width. Can be hidden. |
| Canvas | What is on it? | Takes all the space that is left, for one device or several. |
| Inspector | What is going on inside, and what can I change? | Fixed width. Can be hidden. |

When space runs out, the canvas gives way first and the panes keep their widths. Controls then move
into an overflow menu in a fixed order, the most used last. A control never disappears without a
place to find it.

### Shapes

Three shapes carry most of the interface. Use them for what they mean.

- **A capsule** holds actions that float over or beside a device. Actions that belong together
  share one, and the gap between two capsules separates two kinds of action.
- **A rounded card** groups facts and settings. Its rows have the label on the leading side and the
  value or control on the trailing side.
- **A round tile** is a device in a list. A lit screen inside it means running, an outline means
  stopped, and a dot on its edge gives the state of the mirror.

### Colour

- **The accent** marks what is on, selected or the main thing to do next. In a group of buttons, at
  most one is filled with it.
- **Status:** green is live, yellow is connecting, orange needs a person, and red has failed. Red
  also marks a recording in progress, as it does everywhere else.
- **Pink is an agent at work**, always with the sparkle. It is the one colour that is Tether's own.
- **Everything else is neutral.** A new feature does not bring a colour of its own.
- Colour never works alone. A state also has a shape, a word or a label for VoiceOver.
- A person may choose a [theme](../Packages/TetherTheme/README.md), so take every colour from its
  tokens. Text and marks keep the contrast levels that the theme package sets.

### Marks

- **The sparkle is the agent.** It appears where an agent is working or can be connected, and
  nowhere as decoration.
- **The raised hand is a question** that waits for the person's permission.
- Use SF Symbols in the apps and the matching icon on the web. The same action has the same icon
  everywhere.

### Type

- System fonts and text styles, so text follows the platform.
- Monospaced type is for what comes from the machine and may be copied or compared: tool names,
  identifiers, paths, log lines and code.
- Figures that change use digits of equal width, so that they do not jitter.
- Primary text is the thing itself. Secondary text explains it. If a view needs a third level, it
  probably shows too much.

### Motion

- Motion shows where something went or what a device physically did. A fold follows its hinge, and
  a device on the canvas moves to its new place instead of jumping.
- Interface transitions are short, around a quarter of a second, and settle without bouncing.
- With Reduce Motion on, the change happens at once and nothing is lost.

### Words

- Use the plain name a person would say, and use it everywhere: app, page, command and guide.
- A button says what it does. "Allow Once" is better than "OK".
- A problem says what happened, then what to do. If Tether can do that step, offer the button.
- An empty place says how to fill it.

### Materials and controls

Tether is built from the platform's own controls, materials and glass. That is what makes it feel at
home on a Mac, and it brings accessibility and new system looks for free. The design is in how they
are arranged and what they mean, not in redrawing them.

Draw a control only when the system has none that does the job, as with the device tiles and the
inspector's tabs. A drawn control has to match its neighbours in size, states and keyboard use. The
web pages follow the same shapes and roles with their own components: the
[browser page](../Packages/TetherRemote/Web/README.md) and the [Fleet dashboard](../Fleet/README.md)
say which.

## Where each surface differs

- **Mac app:** the fullest version, and the place where the language is set.
- **Browser page:** the same window in a browser. It must also hold up at a phone's width, with a
  finger and on a slow link.
- **Fleet dashboard:** about many devices and people. It answers first which devices are free, who
  has the others and what is waiting for you. Opening a device leads to the browser page.
- **Linux window:** the Mac window's sidebar, screen and inspector, in the browser page's colours,
  as no system controls are shared by every Linux desktop. It shows no control for what it
  can't do yet. The browser page does more there.
- **iPhone and iPad app:** for looking in and stepping in, away from the desk.

## Pictures of Tether

- Show the product's own window. A drawing may support it and does not replace it.
- Every device shown in public runs Lakeside, the sample app in
  [`Tools/LakesideDemo`](../Tools/LakesideDemo/README.md), and the inspector shows Lakeside's data.
  Never show a real device or real traffic.
- Look at every frame before publishing: a simulator can show the Mac's serial number or region.

## Judging a change

Render it with [`App/Scripts/snapshot.sh`](../App/Scripts/snapshot.sh) and look at the picture
beside the rest of Tether. Then ask:

1. Is the device still the first thing you see?
2. Can you tell what an agent is doing, and stop it?
3. If all colour were removed, would it still make sense?
4. Does it hold up in a narrow window, with a long name, with nothing to show and after a failure?
5. Does it work in light, dark and one other theme?
6. Does the browser page say the same thing in the same place?
7. What could be removed?

This page follows the product. When a better design breaks a rule here, change the rule in the same
commit and say why.
