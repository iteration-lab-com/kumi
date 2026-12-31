<?php

namespace App\Models;

use Illuminate\Database\Eloquent\Attributes\Scope;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Database\Eloquent\Casts\Attribute;
use Illuminate\Database\Eloquent\Model;
use Illuminate\Database\Eloquent\Relations\BelongsTo;
use Illuminate\Database\Eloquent\Relations\BelongsToMany;

class Article extends Model
{
    public $timestamps = false;

    protected $guarded = [];

    public function author(): BelongsTo
    {
        return $this->belongsTo(Author::class);
    }

    public function tags(): BelongsToMany
    {
        return $this->belongsToMany(Tag::class, 'article_tags')->orderBy('tags.id');
    }

    /**
     * What a card shows, with its author and tags loaded for the whole list at once. The body stays in the database.
     */
    #[Scope]
    protected function cards(Builder $query): void
    {
        $query->select('articles.id', 'articles.slug', 'articles.title', 'articles.summary', 'articles.published_ms', 'articles.author_id')
            ->with('author', 'tags');
    }

    /**
     * Titles that start with `$prefix` (lower case): from the prefix up to, not including, the prefix
     * with its last character raised by one. A range on the index of title_key.
     */
    #[Scope]
    protected function titleStartingWith(Builder $query, string $prefix): void
    {
        $upper = substr($prefix, 0, -1).chr(ord(substr($prefix, -1)) + 1);

        $query->where('title_key', '>=', $prefix)->where('title_key', '<', $upper);
    }

    /**
     * The UTC date of publication as `YYYY-MM-DD`.
     */
    protected function publishedOn(): Attribute
    {
        return Attribute::get(fn () => gmdate('Y-m-d', intdiv($this->published_ms, 1000)));
    }

    /**
     * The body's paragraphs: they are separated by an empty line.
     *
     * @return Attribute<list<string>, never>
     */
    protected function paragraphs(): Attribute
    {
        return Attribute::get(fn () => explode("\n\n", $this->body));
    }
}
