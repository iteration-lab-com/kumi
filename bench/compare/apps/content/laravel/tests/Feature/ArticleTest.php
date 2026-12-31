<?php

namespace Tests\Feature;

use Tests\TestCase;

class ArticleTest extends TestCase
{
    public function test_the_article_page_has_the_title_author_date_tags_and_bio(): void
    {
        $this->get('/articles/article-30')->assertOk()->assertSeeInOrder([
            '<h1>Zonal window notes, part 30</h1>',
            'Ada Archer · 2026-10-21',
            '<a href="/tags/architecture">Architecture</a>',
            '<a href="/tags/bicycles">Bicycles</a>',
            '<a href="/tags/design">Design</a>',
            'First paragraph of article 30.',
            '<strong>Ada Archer</strong>',
            'Ada writes about harbours &amp; tides.',
        ], false);
    }

    public function test_the_article_page_renders_each_paragraph_of_the_body_in_its_own_p(): void
    {
        $this->get('/articles/article-30')->assertSeeInOrder([
            '<p>First paragraph of article 30.</p>',
            '<p>Second paragraph.</p>',
            '<p>Third paragraph.</p>',
        ], false);
    }

    public function test_a_title_and_a_paragraph_with_markup_characters_are_escaped_on_the_article_page_and_on_a_card(): void
    {
        $title = 'Amber R&amp;D &lt;notes&gt; &quot;part 7&quot;';

        $this->get('/articles/article-7')
            ->assertOk()
            ->assertSee("<h1>{$title}</h1>", false)
            ->assertSee("<title>{$title} | Field Notes</title>", false)
            ->assertSee('<p>Is 3 &lt; 5 &amp; &quot;quoted&quot;?</p>', false)
            ->assertDontSee('<notes>', false)
            ->assertDontSee('3 < 5', false);

        $this->get('/?page=2')->assertSee($this->article(7).">{$title}</a>", false)->assertDontSee('<notes>', false);
    }

    public function test_more_by_lists_at_most_five_other_articles_of_the_same_author_newest_first_and_never_the_article_itself(): void
    {
        // Ada wrote 3, 6, ... 30.
        $response = $this->get('/articles/article-30')->assertSee('More by Ada Archer');

        $response->assertSeeInOrder(array_map($this->article(...), [27, 24, 21, 18, 15]), false);
        $response->assertDontSee($this->article(12), false)->assertDontSee($this->article(30), false)->assertDontSee($this->article(29), false);
    }

    public function test_an_article_that_does_not_exist_is_404_in_the_layout(): void
    {
        $this->get('/articles/nothing')
            ->assertNotFound()
            ->assertSee('<title>Not found | Field Notes</title>', false)
            ->assertSee('<a class="site-name" href="/">Field Notes</a>', false)
            ->assertSee('Field Notes: a made-up site for measuring web frameworks.');
    }

    public function test_every_kind_of_page_has_the_header_the_search_form_the_footer_the_stylesheet_and_its_own_title(): void
    {
        $pages = [
            '/' => 'Field Notes',
            '/?page=2' => 'Field Notes, page 2',
            '/articles/article-30' => 'Zonal window notes, part 30 | Field Notes',
            '/tags/design' => 'Design | Field Notes',
            '/search?q=amb' => 'Search: amb | Field Notes',
            '/articles/nothing' => 'Not found | Field Notes',
            '/search' => 'Invalid | Field Notes',
        ];

        foreach ($pages as $address => $title) {
            $response = $this->get($address)->assertSee("<title>{$title}</title>", false)->assertSeeInOrder([
                '<a class="site-name" href="/">Field Notes</a>',
                '<a href="/tags/architecture">Architecture</a>',
                '<a href="/tags/bicycles">Bicycles</a>',
                '<a href="/tags/cartography">Cartography</a>',
                '<a href="/tags/design">Design</a>',
                '<a href="/tags/economics">Economics</a>',
                '<form action="/search" method="get">',
                '<input type="text" name="q"',
                '<button>Search</button>',
                'Field Notes: a made-up site for measuring web frameworks.',
            ], false);
            $this->assertMatchesRegularExpression('~<link rel="stylesheet" href="[^"]*/build/assets/site-[\w-]+\.css"~', $response->getContent(), $address);
        }
    }
}
