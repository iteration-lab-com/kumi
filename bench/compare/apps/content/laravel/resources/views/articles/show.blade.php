<x-layout :title="$article->title.' | Field Notes'">
    <article>
        <h1>{{ $article->title }}</h1>
        <p class="meta">{{ $article->author->name }} · {{ $article->published_on }}</p>
        <x-tags :tags="$article->tags" />
        @foreach ($article->paragraphs as $paragraph)
            <p>{{ $paragraph }}</p>
        @endforeach
    </article>
    <aside class="bio">
        <strong>{{ $article->author->name }}</strong>
        <p>{{ $article->author->bio }}</p>
    </aside>
    <h2>More by {{ $article->author->name }}</h2>
    <ul class="more">
        @foreach ($more as $other)
            <li><a href="{{ route('articles.show', $other->slug, false) }}">{{ $other->title }}</a></li>
        @endforeach
    </ul>
</x-layout>
