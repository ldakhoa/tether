# Use the environment's built-in compiler

Use this when the user asks for it, or when Tether's own compiler cannot be installed on this
computer. It takes no edits while the app runs: each change is a new build, and the app starts
again. Tell the user so.

1. Use the current **iPhone and iPad apps and games** skill from Cloud Environment
   and its runner instructions. Check this computer's capabilities. Follow that
   skill to build the target and start its verified runner with a free loopback
   port outside the configured HTTP preview ports. Omit portal options.
   Keep its terminal, port and 64-character build ID, and set `port` and `build` to them.
2. Set up Tether and choose the viewer address as the [skill](../SKILL.md) describes, but leave
   `--follow` out of the viewer commands. The setup command without `--watch` needs only GitHub and npm.
3. For an edit, build again and start a new runner and viewer on other ports. Keep the previous
   preview running until the new one works, then give the user the new link.
4. Follow the compiler skill's source delivery guidance.

If that skill, the compiler or the build is unavailable, give the specific
reason. Keep the user's sources. Never fetch or recreate that compiler.
