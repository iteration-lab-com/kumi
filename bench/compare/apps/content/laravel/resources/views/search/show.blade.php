<x-layout :title="'Search: '.$q.' | Field Notes'">
    <h1>Search: {{ $q }}</h1>
    @forelse ($articles as $article)
        <x-card :article="$article" />
    @empty
        <p class="empty">No articles.</p>
    @endforelse
</x-layout>
