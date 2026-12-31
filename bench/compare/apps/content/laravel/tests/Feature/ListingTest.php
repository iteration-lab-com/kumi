<?php

namespace Tests\Feature;

use Tests\TestCase;

class ListingTest extends TestCase
{
    public function test_ping_answers(): void
    {
        $this->getJson('/ping')->assertOk()->assertExactJson(['ok' => true]);
    }

    public function test_the_first_page_lists_the_20_newest_articles_in_order_each_with_its_author_date_summary_and_link(): void
    {
        $response = $this->get('/')->assertOk()->assertSee('Latest articles');

        $response->assertSeeInOrder(array_map($this->article(...), range(30, 11)), false);
        $response->assertDontSee($this->article(10), false);
        $response->assertSeeInOrder([$this->article(30), 'Zonal window notes, part 30', 'Ada Archer · 2026-10-21', 'Summary of article 30.', $this->article(29)], false);
        $this->assertSame(20, substr_count($response->getContent(), 'class="card"'));
    }

    public function test_the_second_page_lists_the_next_ones_and_newer_and_older_point_to_the_right_pages(): void
    {
        $this->get('/?page=2')
            ->assertOk()
            ->assertSeeInOrder(array_map($this->article(...), range(10, 1)), false)
            ->assertDontSee($this->article(11), false)
            ->assertSeeInOrder(['<a href="/?page=1" rel="prev">Newer</a>', 'Page 2 of 2'], false)
            ->assertDontSee('Older');

        $this->get('/')
            ->assertSeeInOrder(['Page 1 of 2', '<a href="/?page=2" rel="next">Older</a>'], false)
            ->assertDontSee('Newer');
    }

    public function test_a_page_past_the_last_page_0_and_a_page_that_is_not_a_number_are_each_404(): void
    {
        $this->get('/?page=3')->assertNotFound();
        $this->get('/?page=0')->assertNotFound();
        $this->get('/?page=abc')->assertNotFound();
        $this->get('/?page=1')->assertOk();
    }

    public function test_a_card_shows_the_articles_three_tags_as_links_in_order_of_tag_id(): void
    {
        $this->get('/')->assertSeeInOrder([
            $this->article(30),
            '<a href="/tags/architecture">Architecture</a>',
            '<a href="/tags/bicycles">Bicycles</a>',
            '<a href="/tags/design">Design</a>',
            $this->article(29),
        ], false);
    }

    public function test_the_tag_page_lists_only_that_tags_articles_newest_first_with_their_count(): void
    {
        // Every article has the tag but 4, 8, ... 28: 23 articles.
        $response = $this->get('/tags/architecture')->assertOk()->assertSee('<h1>Architecture</h1>', false)->assertSee('23 articles');
        $response->assertSeeInOrder(array_map($this->article(...), [30, 29, 27, 26, 25, 23, 22, 21, 19, 18, 17, 15, 14, 13, 11, 10, 9, 7, 6, 5]), false);
        $response->assertDontSee($this->article(28), false)->assertDontSee($this->article(3), false);
        $response->assertSeeInOrder(['Page 1 of 2', '<a href="/tags/architecture?page=2" rel="next">Older</a>'], false);

        $this->get('/tags/architecture?page=2')
            ->assertOk()
            ->assertSeeInOrder([$this->article(3), $this->article(2), $this->article(1), '<a href="/tags/architecture?page=1" rel="prev">Newer</a>', 'Page 2 of 2'], false)
            ->assertDontSee($this->article(5), false);

        $this->get('/tags/nothing')->assertNotFound();
    }

    public function test_the_search_finds_titles_by_prefix_whatever_the_case_in_order_of_title_at_most_20(): void
    {
        $response = $this->get('/search?q=AMBer')->assertOk()->assertSee('Search: amber');

        // In order of title: "part 1", "part 10" ... "part 19", "part 2", "part 20" ... "part 27".
        $response->assertSeeInOrder(array_map($this->article(...), [1, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 2, 20, 21, 22, 23, 24, 25, 26, 27]), false);
        $response->assertDontSee($this->article(28), false)->assertDontSee($this->article(30), false);
        $this->assertSame(20, substr_count($response->getContent(), 'class="card"'));

        $this->get('/search?q=+Zon+')->assertOk()->assertSee('Search: zon')->assertSee($this->article(30), false);
    }

    public function test_a_search_with_no_match_says_so_and_a_missing_an_empty_and_an_invalid_q_are_each_422(): void
    {
        $this->get('/search?q=zzz')->assertOk()->assertSee('No articles.')->assertDontSee('class="card"', false);

        $this->get('/search')->assertUnprocessable();
        $this->get('/search?q=')->assertUnprocessable();
        $this->get('/search?q=50%25')->assertUnprocessable()->assertSee('Field Notes: a made-up site');
    }
}
