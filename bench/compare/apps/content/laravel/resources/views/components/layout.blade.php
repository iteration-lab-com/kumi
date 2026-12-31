@props(['title' => 'Field Notes'])
<!DOCTYPE html>
<html lang="en">
    <head>
        <meta charset="utf-8">
        <meta name="viewport" content="width=device-width, initial-scale=1">
        <title>{{ $title }}</title>
        @vite(['resources/css/site.css', 'resources/js/app.js'])
    </head>
    <body>
        <header class="site-header"><div>
            <a class="site-name" href="{{ route('home', absolute: false) }}">Field Notes</a>
            <nav>
                @foreach (['Architecture', 'Bicycles', 'Cartography', 'Design', 'Economics'] as $name)
                    <a href="{{ route('tags.show', strtolower($name), false) }}">{{ $name }}</a>
                @endforeach
            </nav>
            <form action="{{ route('search', absolute: false) }}" method="get">
                <input type="text" name="q" aria-label="Search articles">
                <button>Search</button>
            </form>
        </div></header>
        <main>
            {{ $slot }}
        </main>
        <footer class="site-footer"><div>Field Notes: a made-up site for measuring web frameworks.</div></footer>
    </body>
</html>
