@props(['tags'])
<ul class="tags">
    @foreach ($tags as $tag)
        <li><a href="{{ route('tags.show', $tag->slug, false) }}">{{ $tag->name }}</a></li>
    @endforeach
</ul>
