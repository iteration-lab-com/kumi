<?php

namespace App\Http\Controllers\Concerns;

use Illuminate\Http\Request;

trait Paginates
{
    private const PER_PAGE = 20;

    /**
     * The page the request asks for and the number of pages of a list of `$total`. A `page` that is
     * not written in digits, or is not one of the pages, is a page that does not exist.
     *
     * @return array{int, int}
     */
    protected function page(Request $request, int $total): array
    {
        $pages = max(1, (int) ceil($total / self::PER_PAGE));
        $page = $request->query('page', '1');

        abort_unless(is_string($page) && ctype_digit($page) && $page >= 1 && $page <= $pages, 404);

        return [(int) $page, $pages];
    }
}
