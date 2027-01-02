# Show what a pull request changes on the screen

Two GitHub Actions take a picture of your SwiftUI app and of each of its previews, before and after a
pull request, and show the ones that differ in one comment. They run on GitHub's Linux computers,
with no Mac and no simulator. [Tether Preview](../Tools/tether-preview/README.md) compiles the app, so what it
[does not support](../Tools/tether-preview/swiftui/README.md#limits) is missing here too.

## Add it to your repository

Save this as `.github/workflows/preview.yml`, and put the source folder of your app in place of
`MyApp`:

```yaml
name: Preview
on:
  pull_request:
    paths: ["**.swift", "**.xcassets/**", "**.xcstrings", "**/Package.resolved"]
  push:
    branches: [main]
concurrency:
  group: preview-${{ github.ref }}
  cancel-in-progress: ${{ github.event_name == 'pull_request' }}
permissions:
  contents: read
jobs:
  pictures:
    runs-on: ubuntu-24.04
    steps:
      - uses: actions/checkout@v7
        with:
          fetch-depth: 2
          persist-credentials: false
      - uses: ldakhoa/tether/.github/actions/preview-pictures@main
        with:
          app: MyApp
  comment:
    if: github.event_name == 'pull_request'
    needs: pictures
    runs-on: ubuntu-latest
    permissions:
      contents: write
      pull-requests: write
    steps:
      - uses: ldakhoa/tether/.github/actions/preview-comment@main
```

The app is one Swift file, or the source folder of one app target. It needs no Xcode project, but if
there is one, its [Swift packages](../Tools/tether-preview/swiftui/README.md#swift-packages) are found
through it. To stay on one version of Tether, write a commit in place of `main`, the same one twice.

A run takes about 2 minutes for a small app. The runtime that every app shares is downloaded. Right
after Tether has changed it, there may be
[no build of it yet](../Tools/tether-preview/swiftui/hot/README.md#the-runtime-is-built-once). The
first run then builds it and takes about 13 minutes. GitHub keeps the runtime for later runs. A pull
request can use what a run on `main` has kept. That is why the workflow also runs there, where it
takes no pictures.

| Input of `preview-pictures` | What it is |
| --- | --- |
| `app` | The app's folder or file, from the root of the repository |
| `name` | Its name in the comment. Without one, the name of the folder |
| `device` | `iphone`, which is the default, `ipad` or `iphone-duo`, which is closed |
| `looks` | One or more of `light`, `dark` and `large-text`, and languages such as `fr`, with spaces between them. The default is `light` |

For several apps, use the action once for each, in the same job or in one job each. They share the
comment.

## What the comment shows

- Each picture that is not the same as before, with the preview's file and line: changed, new or
  removed. A preview that stops as it opens says why.
- The compiler's errors, if the app no longer compiles in Tether Preview. The job does not fail
  for that, as your app can use something that only Xcode has.
- Nothing, if nothing looks different. There is no comment then, unless there was one before, which
  says so from then on.

A later commit changes the same comment. The files of the run have the pictures too, with a page to
look at them, for 14 days.

The same code always gives the same picture. In the app it is 9:41 on January 5, 2027, and a second
after it opened. Animations are always as far, and random numbers are the same ones. The app has no
network, so give a preview the data that it shows.

## Pull requests from forks

GitHub gives a run for a fork no right to comment. The pictures are then only in the files of the run. To
show them in a comment too, take the `comment` job out of the workflow above and save it as a workflow of
its own. It runs after the first one, with the rights of your repository, and never runs code of
the pull request:

```yaml
name: Preview comment
on:
  workflow_run:
    workflows: [Preview]
    types: [completed]
permissions: {}
jobs:
  comment:
    if: github.event.workflow_run.event == 'pull_request' && github.event.workflow_run.conclusion == 'success'
    runs-on: ubuntu-latest
    permissions:
      actions: read
      contents: write
      pull-requests: write
    steps:
      - uses: ldakhoa/tether/.github/actions/preview-comment@main
```

Do not run `preview-pictures` on `pull_request_target`. That would build a stranger's code with your
repository's rights, and the action refuses it.

## Where the pictures are

A comment can only show pictures that have an address. They go into a commit in your repository that
belongs to no branch: `refs/tether-preview/12` keeps the ones of pull request 12. A clone does not
fetch them, and who can see the repository can see them. To remove the pictures of a pull request:

```sh
git push origin --delete refs/tether-preview/12
```

## On your computer

With the [compiler set up](../Tools/tether-preview/swiftui/README.md#set-up-once) and Python's
Playwright installed, take the same pictures of what you have changed:

```sh
git worktree add ../before main
Tools/tether-preview/swiftui/build.py pictures path/to/App changes --before ../before/path/to/App --look light dark
```

Open `changes/index.html` to see them. Without `--before`, every picture is kept.
