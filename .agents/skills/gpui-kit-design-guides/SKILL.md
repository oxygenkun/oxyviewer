---
name: gpui-kit-design-guides
description: Design or review OxyViewer GPUI Kit screens, desktop interactions, visual states, accessibility and interface copy.
---

# GPUI Kit design

Identify the primary task and the states the user must distinguish. Deliver
the requested design, implementation or review in the host's visual language.
Consult the relevant [design guide](references/design-guides.md) sections for
the surface being changed. For Rust implementation use [GPUI Kit](../gpui-kit/SKILL.md).

## Acceptance

- Preserve semantic theme tokens, desktop density and keyboard access. Use
  buttons for commands and links for external destinations.
- Check affected states such as focus, selection, disabled, loading and errors.
  Escape dismisses the top overlay and restores focus to its trigger.
  Destructive actions identify the object and consequence.
- Inspect the result at relevant window sizes, themes and locales. Exercise
  changed interactions where runnable. For reviews, tie findings to observable
  behavior and distinguish suspected issues from reproduced ones.
