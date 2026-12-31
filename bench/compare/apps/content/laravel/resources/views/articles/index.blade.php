<x-layout :title="$page > 1 ? 'Field Notes, page '.$page : 'Field Notes'">
    <h1>Latest articles</h1>
    @foreach ($articles as $article)
        <x-card :article="$article" />
    @endforeach
    <x-pages :base="route('home', absolute: false)" :page="$page" :pages="$pages" />
</x-layout>
