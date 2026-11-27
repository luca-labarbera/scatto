# Scatto. — Brand identity

**Strict code. Instant feedback.**

Secondary line: A native programming language for humans and AI agents.

## Mark and wordmark

The lightning geometry is exactly the SVG path from the previous chat proposal, with original 70×70 viewBox and orange #F97316. Lowercase `scatto.` including final period is the brand wordmark; plain `Scatto` in prose, lowercase `scatto` for CLI and `.scatto` for source files. No claim of trademark registration. The original chat's rendered font cannot be identified reliably from its component markup; the downloadable visual identity uses the close, deliberate replacement **Inter Display Bold** (700), with Inter Regular/Medium for text and JetBrains Mono for code. Wordmark logos are outlined so they look identical without installed fonts. The typography is a design choice, not a claim that the chat used this exact font.

| Role | Value |
|---|---|
| Primary lightning | #F97316 |
| Ink | #111827 |
| Light background | #FFFFFF |
| Dark background | #111827 |
| Dark-mode wordmark | #F9FAFB |
| Secondary text | #64748B light / #94A3B8 dark |
| Font display | Inter Display Bold 700 |
| Font body | Inter Regular 400 / Medium 500 |
| Code font | JetBrains Mono Regular 400 |

## Files

- `lightning.svg`: exact original vector mark, transparent background.
- `logo-light.svg`, `logo-dark.svg`: horizontal mark + outlined wordmark on transparent canvas, named for intended background.
- `wordmark-light.svg`, `wordmark-dark.svg`: wordmark only, outlined.
- `logo-editable.svg`: editable text-based variant, needs Inter Display installed.
- `logo-light.png`, `logo-dark.png`: transparent raster exports for convenience.
- `app-icon.svg`: dark rounded square with centered original lightning.
- `brand-preview.svg`, `brand-preview.png`: light and dark brand lockup, typography specimen.

Minimum size mark 24 px, horizontal logo 120 px. Leave clear space around mark >= 15% of mark width; never stretch, rotate, add gradients, shadows or outlines. Flat orange mark; dark/light wordmark according to background contrast. Use full horizontal lockup for website/repo readme, mark alone for CLI icon and favicon. The period is part of wordmark. No mandatory mascot. Voice: concise, technical, confident; no unmeasured speed claims. Keep code examples in monospace and brand headline in display sans. SVG assets are editable vector paths; do not reconstruct from PNG.

## Fonts

- Inter / Inter Display: https://rsms.me/inter/ and https://github.com/rsms/inter/releases — SIL Open Font License (verify downloaded release license).
- JetBrains Mono: https://www.jetbrains.com/lp/mono/ — SIL Open Font License (verify downloaded release license).

Font binaries are not included. Install fonts from official sources if editing text; outlined SVGs need no fonts. The editable SVG and preview typography use font-family fallbacks. Logo is newly recreated from the supplied in-chat vector path and selected typography; external font licenses remain independent of Scatto project licensing.
