# Rinci Gate site

The install page for Rinci Gate: one static page built with Astro 5, Tailwind CSS 4, and the
[`@rinci/brand`](https://github.com/rinci-labs/brand) package. `astro.config.mjs` sets its address,
`https://gate.rin.ci`.

## Local development

Install [Bun](https://bun.sh) (the version in `.bun-version`), then:

```sh
bun install --frozen-lockfile
bun run dev      # http://localhost:4321
bun run check    # type-check the Astro files
bun run build    # writes dist/
```

## What the page offers to download

Nothing is hard-coded. While building, `src/lib/release.ts` asks GitHub for the latest release of
`rinci-labs/gate` and the page follows the answer:

| GitHub says | The page |
|---|---|
| A release exists | Offers its `gate.exe` and `SHA256SUMS.txt`, names the version, links the source |
| The repository is public, with no release | Says "Not released yet", links the source |
| The repository is private | Says "Not released yet", and does not call the code open or link to it |

Any other answer stops the build, so a network problem cannot publish a dead download button.
**Redeploy after publishing a release**, or the page keeps offering the previous one: a release is
a tag, not a push to `main`, so it does not start a build by itself (see Deploying).

To build without the lookup (offline, or to look at a state on purpose), set `GATE_RELEASE` to
`none` or to a tag:

```sh
GATE_RELEASE=v0.1.0 bun run build
```

## Where the content comes from

- **Text**: `src/content/site.ts`. Every sentence restates `README.md` or `SECURITY.md` in the
  repository root. Change the app's documentation first, then this file.
- **The picture of the window**: `src/assets/window.png` is drawn by the app's own renderer with
  sample profiles, not photographed. After the window's look changes:

  ```sh
  cargo test          # in the repository root; writes target/preview/main-200.png
  cd site && bun run shot
  ```

- **The share card**: `public/og.png`, rendered with [`@rinci/og`](https://github.com/rinci-labs/og).
  The package is not on npm, so run its command from a built checkout of that repository:

  ```sh
  bun ../../og/dist/cli.js --title "Every VPN on your PC," --subtitle "in one window." --chip "gate.rin.ci" --background matrix --out public/og.png
  ```

- **The icon**: `public/favicon.ico` is a copy of `packaging/gate.ico`.

## Deploying

Cloudflare Pages, like the other RINCI sites. The Pages project `rinci-gate` is connected to this
repository: every push to `main` is built and published by Cloudflare, and every other branch gets
a preview address.

| Setting | Value |
|---|---|
| Production branch | `main` |
| Root directory | `site` |
| Build command | `bun run build` |
| Build output directory | `dist` |
| Custom domain | `gate.rin.ci` |

A release is not a push to `main`, so the release workflow asks Cloudflare for a build itself,
through the project's deploy hook `release`. Its address is the repository secret
`PAGES_DEPLOY_HOOK`; whoever has it can start a build and nothing more. To publish by hand
instead: Cloudflare dashboard, Workers & Pages, `rinci-gate`, Deployments, and retry the latest
production deployment.

`public/_headers` keeps the page out of other sites' frames. The page offers a program to
download, and a framed page is one where a click can be steered.
