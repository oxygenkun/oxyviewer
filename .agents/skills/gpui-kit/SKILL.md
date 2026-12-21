---
name: gpui-kit
description: Implement, debug or test Rust GPUI Kit views, state, actions and interactions in OxyViewer’s experimental desktop host.
---

# GPUI Kit implementation

Deliver the requested interaction in `apps/desktop-gpui` with focused coverage.
Check APIs and enabled features against the pinned dependencies in
[the host manifest](../../../apps/desktop-gpui/Cargo.toml) and their source.
Keep the existing host setup when upstream examples differ.

Use Kit controls or compose pinned Base primitives under the
[project interaction policy](../../../AGENTS.md). Retain state and subscriptions
with their owner. Key repeated elements by stable domain identity.

## References by task

- Choose controls with [component conventions](references/conventions.md) and
  the [catalog](references/component-catalog.md). See [usage](references/usage.md)
  and [recipes](references/recipes.md) for examples.
- Use the relevant [coding guide](references/coding-guides.md) sections for
  ownership, rendering and API decisions. For visible design, use
  [GPUI Kit design guidance](../gpui-kit-design-guides/SKILL.md).
- For specific mechanisms see [actions](references/gpui/action.md),
  [focus](references/gpui/focus-handle.md), [events](references/gpui/event.md),
  [entities](references/gpui/entity.md), [identity](references/gpui/element-id.md),
  [contexts](references/gpui/context.md), [async](references/gpui/async.md),
  [globals](references/gpui/global.md), [layout](references/gpui/layout-style.md)
  or [elements](references/gpui/element.md).

## Acceptance

Check the production view's observable outcome, including state and focus where
relevant. Use [interaction tests](references/gpui/test.md) supported by this
build. For visible changes, exercise the real flow with an isolated profile
(`pnpm gpui:dev --temporary`). Use [the host checks](../../../CONTRIBUTING.md#experimental-gpui-viewer)
for applicable smoke, Metal readback or performance evidence. Distinguish
offscreen assertions from behavior observed in the running window.
