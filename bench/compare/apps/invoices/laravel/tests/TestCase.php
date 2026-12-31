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
     * The header that signs a user in.
     *
     * @return array<string, string>
     */
    protected function as(int $user): array
    {
        return ['x-kumi-actor' => "{$user}:user"];
    }
}
