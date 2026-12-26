// SPDX-License-Identifier: BSD-2-Clause-Patent
#include <Uefi.h>
#include <Library/SerialPortLib.h>
#include <Library/UefiRuntimeServicesTableLib.h>

#define EMIT(s) SerialPortWrite ((UINT8 *)(s), sizeof (s) - 1)
EFI_STATUS EFIAPI UefiMain (EFI_HANDLE Image, EFI_SYSTEM_TABLE *System)
{
  SerialPortInitialize ();
  EMIT ("\r\nCLIMB UEFI REACHED\r\n");
  if (System->Hdr.Signature != EFI_SYSTEM_TABLE_SIGNATURE ||
      System->BootServices == NULL || System->RuntimeServices == NULL) {
    EMIT ("CLIMB UEFI FAIL\r\n");
  } else {
#ifdef CLIMB_CONTROL
    EMIT ("CLIMB UEFI CONTROL\r\n");
#else
    EMIT ("CLIMB UEFI PASS\r\n");
#endif
  }
  gRT->ResetSystem (EfiResetShutdown, EFI_SUCCESS, 0, NULL);
  return EFI_DEVICE_ERROR;
}
