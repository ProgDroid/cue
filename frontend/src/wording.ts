import type { Link } from '@/api/connections'

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec']

/** "1 film", "2 films". */
export const count = (n: number, word: string): string => `${n} ${word}${n === 1 ? '' : 's'}`

/** When a source was last read, in the reader's own time: "last read 21 Dec, 04:01". */
export function lastRead(link: Link): string {
  if (link.readAt === null) return 'not read yet'
  const d = new Date(link.readAt * 1000)
  const two = (n: number) => String(n).padStart(2, '0')
  return `last read ${d.getDate()} ${MONTHS[d.getMonth()]}, ${two(d.getHours())}:${two(d.getMinutes())}`
}

/** What to ask before a source is changed or left. */
export const removes = (source: string, whose: string): string =>
  `This removes what ${source} added for ${whose}. Ratings and statuses set in cue stay.`
  + (source === 'Plex' ? ' Films no longer on Plex cannot be read again.' : '')
