#include "greeting.h"

// Not a module Python can import: linking one needs no Python headers
extern "C" const char* PyInit_extension() { return greeting(); }
