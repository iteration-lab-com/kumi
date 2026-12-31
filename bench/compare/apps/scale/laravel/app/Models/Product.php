<?php

namespace App\Models;

use App\Models\Concerns\HasOwner;
use Illuminate\Database\Eloquent\Model;

class Product extends Model
{
    use HasOwner;
}
