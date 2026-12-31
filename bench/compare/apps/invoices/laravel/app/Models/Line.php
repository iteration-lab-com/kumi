<?php

namespace App\Models;

use Illuminate\Database\Eloquent\Attributes\Scope;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Database\Eloquent\Model;
use Illuminate\Database\Eloquent\Relations\BelongsTo;

class Line extends Model
{
    public $timestamps = false;

    protected $fillable = ['description', 'quantity', 'unit_price'];

    public function invoice(): BelongsTo
    {
        return $this->belongsTo(Invoice::class);
    }

    /**
     * The columns of a line as it is shown, with its amount computed by the database.
     */
    #[Scope]
    protected function withAmount(Builder $query): void
    {
        $query->select('id', 'description', 'quantity', 'unit_price')->selectRaw('quantity * unit_price as amount');
    }
}
