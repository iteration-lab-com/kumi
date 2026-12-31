<?php

namespace App\Http\Controllers;

use App\Models\Article;
use Illuminate\Http\Request;
use Illuminate\View\View;

class SearchController extends Controller
{
    private const MAX_QUERY_LENGTH = 40; // bench-edit

    /**
     * Up to 20 articles whose title starts with `q`, in order of title.
     */
    public function show(Request $request): View
    {
        $q = $request->query('q');
        $q = is_string($q) ? strtolower(trim($q, ' ')) : '';

        abort_unless(strlen($q) >= 1 && strlen($q) <= self::MAX_QUERY_LENGTH && preg_match('/\A[a-z0-9 ]+\z/', $q), 422);

        return view('search.show', [
            'q' => $q,
            'articles' => Article::cards()->titleStartingWith($q)->orderBy('title_key')->orderBy('id')->limit(20)->get(),
        ]);
    }
}
