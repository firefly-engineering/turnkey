#pragma once

const char* greeting();

#ifdef __ELF__
// A weak undefined object (`nm` type `v`) that nothing defines, referenced by
// the executable and the link group alike, as the C runtime's weak functions
// (`w`) are: link-group-binary must not require it
asm(".weak turnkey_optional_object\n"
    ".type turnkey_optional_object, %object\n"
    ".pushsection .data\n"
    ".quad turnkey_optional_object\n"
    ".popsection\n");
#endif
