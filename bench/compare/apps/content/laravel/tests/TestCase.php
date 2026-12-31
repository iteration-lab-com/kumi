<?php

namespace Tests;

use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Foundation\Testing\TestCase as BaseTestCase;

abstract class TestCase extends BaseTestCase
{
    use RefreshDatabase;

    /**
     * Every test starts from the rows of DatabaseSeeder, in a transaction that is rolled back.
     */
    protected $seed = true;

    /**
     * The link to an article as a page writes it, closing quote included ("article-1" is not "article-10").
     */
    protected function article(int $n): string
    {
        return 'href="/articles/article-'.$n.'"';
    }
}
