<x-layout :title="$tag->name.' | Field Notes'">
    <h1>{{ $tag->name }}</h1>
    <p class="meta">{{ $count }} {{ Str::plural('article', $count) }}</p>
    @foreach ($articles as $article)
        <x-card :article="$article" />
    @endforeach
    <x-pages :base="route('tags.show', $tag->slug, false)" :page="$page" :pages="$pages" />
</x-layout>
