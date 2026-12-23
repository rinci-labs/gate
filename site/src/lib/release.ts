/**
 * Which gate.exe the page offers, found out once while the site builds.
 *
 * The page never links to a file that is not there. GitHub answers
 * `/releases/latest` in three ways, and each is a different page:
 *
 *   302 to /releases/tag/<tag>   a release exists: offer it
 *   302 to /releases             the repository is public, nothing released yet
 *   404                          the repository is private (or gone)
 *
 * Anything else stops the build, because a guess here would publish either a
 * dead download button or a page that hides a real release. Redeploy the site
 * after publishing a release so the page picks it up.
 *
 * `GATE_RELEASE` skips the lookup, for working offline and for looking at
 * either state on purpose: `none`, or a tag such as `v0.1.0`.
 */

export interface Release {
  /** The version tag, such as `v0.1.0`. */
  tag: string
  exe: string
  sums: string
  notes: string
}

export interface Published {
  /** The repository can be read without signing in. */
  source: boolean
  release: Release | null
}

function release(github: string, tag: string): Release {
  const files = `${github}/releases/download/${tag}`
  return {
    tag,
    exe: `${files}/gate.exe`,
    sums: `${files}/SHA256SUMS.txt`,
    notes: `${github}/releases/tag/${tag}`,
  }
}

export async function published(repo: string): Promise<Published> {
  const github = `https://github.com/${repo}`

  const forced = process.env.GATE_RELEASE
  if (forced === "none") return { source: false, release: null }
  if (forced) return { source: true, release: release(github, forced) }

  const latest = `${github}/releases/latest`
  const response = await fetch(latest, { redirect: "manual" })
  if (response.status === 404) return { source: false, release: null }
  if (response.status === 302) {
    const tag = response.headers.get("location")?.match(/\/releases\/tag\/([^/?#]+)$/)?.[1]
    return { source: true, release: tag ? release(github, tag) : null }
  }
  throw new Error(
    `${latest} answered ${response.status}, so the build cannot tell whether a release exists. ` +
      `Try again, or set GATE_RELEASE to "none" or to a tag.`,
  )
}
