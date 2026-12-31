<?php

namespace App\Http\Controllers;

use App\Http\Controllers\Concerns\Paginates;
use App\Models\Tag;
use Illuminate\Http\Request;
use Illuminate\View\View;

class TagController extends Controller
{
    use Paginates;

    /**
     * The articles of one tag, newest first, 20 to a page.
     */
    public function show(Request $request, string $slug): View
    {
        $tag = Tag::where('slug', $slug)->firstOrFail();
        $count = $tag->articles()->count();
        [$page, $pages] = $this->page($request, $count);

        return view('tags.show', [
            'tag' => $tag,
            'count' => $count,
            'articles' => $tag->articles()->cards()->orderByPivot('article_id', 'desc')->forPage($page, self::PER_PAGE)->get(),
            'page' => $page,
            'pages' => $pages,
        ]);
    }
}
