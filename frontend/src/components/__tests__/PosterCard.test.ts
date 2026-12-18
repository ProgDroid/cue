import { mount } from '@vue/test-utils'
import { describe, it, expect } from 'vitest'
import PosterCard from '../PosterCard.vue'
import type { Title, WatchState } from '@/types'

const title: Title = {
  id: 7, imdbId: 'tt7', title: 'Frieren', year: 2023, services: ['crunchyroll'],
  type: 'series', genres: ['Animation'], score: 9.0, anilistScore: null, len: '28 eps',
  status: 'unseen', newEpisodes: false, rating: null, newSince: null,
}

const unseen: WatchState = { status: 'unseen', newEpisodes: false }

describe('PosterCard', () => {
  it('renders a lazy <img> pointing at the poster endpoint', () => {
    const w = mount(PosterCard, { props: { title, state: unseen } })
    const img = w.find('img')
    expect(img.exists()).toBe(true)
    expect(img.attributes('src')).toBe('/api/titles/7/poster')
    expect(img.attributes('loading')).toBe('lazy')
  })

  it('hides the image (revealing placeholder) when it fails to load', async () => {
    const w = mount(PosterCard, { props: { title, state: unseen } })
    await w.find('img').trigger('error')
    expect(w.find('img').isVisible()).toBe(false)
  })

  it('emits select on card click and find-similar on ✦', async () => {
    const w = mount(PosterCard, { props: { title, state: unseen } })
    await w.get('[data-test="card"]').trigger('click')
    expect(w.emitted('select')?.[0]).toEqual([7])
    await w.get('[data-test="find-similar"]').trigger('click')
    expect(w.emitted('find-similar')?.[0]).toEqual([title])
  })

  it.each([
    ['unseen', false, []],
    ['in_progress', false, ['progress-badge']],
    ['watched', false, ['watched-badge']],
    ['watched', true, ['watched-badge', 'new-episodes-badge']],
  ] as const)('%s with newEpisodes=%s shows %j', (status, newEpisodes, shown) => {
    const w = mount(PosterCard, { props: { title, state: { status, newEpisodes } } })
    const badges = ['progress-badge', 'watched-badge', 'new-episodes-badge']
    expect(badges.filter((b) => w.find(`[data-test="${b}"]`).exists())).toEqual(shown)
  })

  it('is keyboard-activatable and labels its service identity', async () => {
    const w = mount(PosterCard, { props: { title, state: unseen } })
    const card = w.get('[data-test="card"]')
    expect(card.attributes('role')).toBe('button')
    expect(card.attributes('tabindex')).toBe('0')
    await card.trigger('keydown.enter')
    expect(w.emitted('select')?.[0]).toEqual([7])
    // Service is conveyed by a labelled dot, not colour alone.
    expect(w.find('.svc-dot').attributes('aria-label')).toBe('Crunchyroll')
  })

  it('shows the AniList pill when anilistScore is present, hiding the generic pill', () => {
    const base = title
    const w = mount(PosterCard, { props: { title: { ...base, score: 7.4, anilistScore: 8.6 }, state: unseen } })
    expect(w.find('[data-test="anilist-badge"]').exists()).toBe(true)
    expect(w.find('[data-test="score-badge"]').exists()).toBe(false)
    expect(w.text()).toContain('8.6')
  })

  it('falls back to the generic Rating pill when anilistScore is null', () => {
    const base = title
    const w = mount(PosterCard, { props: { title: { ...base, score: 7.4, anilistScore: null }, state: unseen } })
    expect(w.find('[data-test="anilist-badge"]').exists()).toBe(false)
    expect(w.find('[data-test="score-badge"]').exists()).toBe(true)
    expect(w.text()).toContain('7.4')
  })
})
