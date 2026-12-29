/* Just enough of the C library's headers to build the encryption code for
   another system, without needing that system's own files. */
#ifndef RITSU_ASSERT_H
#define RITSU_ASSERT_H
#define assert(condition) ((void)0)
#define static_assert _Static_assert
#endif
