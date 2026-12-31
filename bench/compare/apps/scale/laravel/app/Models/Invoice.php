<?php

namespace App\Models;

use App\Models\Concerns\HasOwner;
use Illuminate\Database\Eloquent\Model;

class Invoice extends Model
{
    use HasOwner;
}
