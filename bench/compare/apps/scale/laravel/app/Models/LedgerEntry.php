<?php

namespace App\Models;

use Illuminate\Database\Eloquent\Attributes\Scope;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Database\Eloquent\Model;

class LedgerEntry extends Model
{
    public $timestamps = false;

    protected $table = 'ledger';

    protected $fillable = ['source', 'ref_id', 'amount', 'note'];

    /**
     * The entries of one row of one of the ten tables.
     */
    #[Scope]
    protected function of(Builder $query, Model $row): void
    {
        $query->where('source', $row->getTable())->where('ref_id', $row->getKey());
    }
}
