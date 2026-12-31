@props(['base', 'page', 'pages'])
<nav class="pages">
    @if ($page > 1)<a href="{{ $base }}?page={{ $page - 1 }}" rel="prev">Newer</a>@else<span></span>@endif
    <span class="count">Page {{ $page }} of {{ $pages }}</span>
    @if ($page < $pages)<a href="{{ $base }}?page={{ $page + 1 }}" rel="next">Older</a>@else<span></span>@endif
</nav>
