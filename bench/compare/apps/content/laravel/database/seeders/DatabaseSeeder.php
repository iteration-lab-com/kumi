<?php

namespace Database\Seeders;

use Illuminate\Database\Seeder;
use Illuminate\Support\Facades\DB;

class DatabaseSeeder extends Seeder
{
    /**
     * The rows the tests start from: 3 authors, 4 tags and 30 articles, each with three tags.
     * Article n is by author (n mod 3) + 1 and has every tag but tag (n mod 4) + 1. Article 7 has
     * a title and a first paragraph that must be escaped, and article 30 a title of its own.
     */
    public function run(): void
    {
        DB::table('authors')->insert([
            ['id' => 1, 'name' => 'Ada Archer', 'bio' => 'Ada writes about harbours & tides.'],
            ['id' => 2, 'name' => 'Ben Brook', 'bio' => 'Ben draws maps.'],
            ['id' => 3, 'name' => 'Cleo Castell', 'bio' => 'Cleo repairs bicycles.'],
        ]);
        DB::table('tags')->insert([
            ['id' => 1, 'slug' => 'architecture', 'name' => 'Architecture'],
            ['id' => 2, 'slug' => 'bicycles', 'name' => 'Bicycles'],
            ['id' => 3, 'slug' => 'cartography', 'name' => 'Cartography'],
            ['id' => 4, 'slug' => 'design', 'name' => 'Design'],
        ]);

        foreach (range(1, 30) as $n) {
            $title = match ($n) {
                7 => 'Amber R&D <notes> "part 7"',
                30 => 'Zonal window notes, part 30',
                default => "Amber harbour notes, part {$n}",
            };
            $paragraphs = ["First paragraph of article {$n}.", 'Second paragraph.', 'Third paragraph.'];
            if ($n === 7) {
                $paragraphs[0] = 'Is 3 < 5 & "quoted"?';
            }

            DB::table('articles')->insert([
                'id' => $n,
                'slug' => "article-{$n}",
                'author_id' => $n % 3 + 1,
                'title' => $title,
                'title_key' => strtolower($title),
                'summary' => "Summary of article {$n}.",
                'body' => implode("\n\n", $paragraphs),
                'published_ms' => 1790000000000 + $n * 86400000,
            ]);
            foreach (array_diff([1, 2, 3, 4], [$n % 4 + 1]) as $tag) {
                DB::table('article_tags')->insert(['tag_id' => $tag, 'article_id' => $n]);
            }
        }
    }
}
