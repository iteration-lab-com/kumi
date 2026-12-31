@props(['article'])
<article class="card">
    <h2><a href="{{ route('articles.show', $article->slug, false) }}">{{ $article->title }}</a></h2>
    <p class="meta">{{ $article->author->name }} · {{ $article->published_on }}</p>
    <p>{{ $article->summary }}</p>
    <x-tags :tags="$article->tags" />
</article>
