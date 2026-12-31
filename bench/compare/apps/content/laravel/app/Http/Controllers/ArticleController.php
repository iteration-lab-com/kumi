<?php

namespace App\Http\Controllers;

use App\Http\Controllers\Concerns\Paginates;
use App\Models\Article;
use Illuminate\Http\Request;
use Illuminate\View\View;

class ArticleController extends Controller
{
    use Paginates;

    /**
     * The newest articles, 20 to a page.
     */
    public function index(Request $request): View
    {
        [$page, $pages] = $this->page($request, Article::count());

        return view('articles.index', [
            'articles' => Article::cards()->latest('id')->forPage($page, self::PER_PAGE)->get(),
            'page' => $page,
            'pages' => $pages,
        ]);
    }

    /**
     * One article, with its author's five newest other articles.
     */
    public function show(string $slug): View
    {
        $article = Article::where('slug', $slug)->firstOrFail();

        return view('articles.show', [
            'article' => $article,
            'more' => $article->author->articles()->whereKeyNot($article->id)->latest('id')->limit(5)->get(['id', 'slug', 'title']),
        ]);
    }
}
